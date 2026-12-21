//! Imported events keep the exact bytes and signature created by the original signer.
//! Their original numeric project and user IDs belong to the issuing database.
use super::*;
use crate::exchange_core::{err, R};
use std::collections::{BTreeMap, HashSet};

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Proof {
    pub seq: i64,
    pub payload: String,
    pub hash: String,
    pub signature: String,
    pub key: String,
}
impl Proof {
    fn checked(&self) -> R<StoredAuditPayload> {
        let event: StoredAuditPayload = serde_json::from_str(&self.payload).map_err(err)?;
        let mut digest = Sha256::new();
        digest.update(event.previous_hash.as_bytes());
        digest.update(self.payload.as_bytes());
        let fp = sha256_hex(&B64.decode(&self.key).map_err(err)?);
        if self.seq < 1
            || event.event_id.is_empty()
            || event.project_id < 1
            || format!("{:x}", digest.finalize()) != self.hash
            || fp[..16].to_uppercase() != event.key_fingerprint
        {
            return Err("Нарушена целостность подписанного события в файле.".into());
        }
        verify_signature(&self.hash, &self.signature, &self.key)?;
        Ok(event)
    }
}
pub fn verify_chain(proofs: &[Proof]) -> R<()> {
    let mut owners = HashMap::new();
    let mut events = HashSet::new();
    let mut links = Vec::new();
    for proof in proofs {
        let event = proof.checked()?;
        if owners
            .insert(proof.hash.as_str(), event.project_id)
            .is_some()
            || !events.insert(event.event_id)
        {
            return Err("Повтор идентификатора в подписанной истории.".into());
        }
        if !event.previous_hash.is_empty() {
            links.push((event.previous_hash, event.project_id))
        }
    }
    if links
        .iter()
        .any(|(hash, project)| owners.get(hash.as_str()) != Some(project))
    {
        return Err("В подписанной истории отсутствует связанное событие.".into());
    }
    Ok(())
}

pub fn import(c: &Connection, project: i64, proofs: &[Proof]) -> R<usize> {
    let mut inserted = 0;
    for proof in proofs {
        let event = proof.checked()?;
        let previous: Option<(i64, String)> = c
            .query_row(
                "SELECT project_id,event_hash FROM audit_event WHERE event_id=?1 UNION ALL
             SELECT project_id,event_hash FROM exchange_history WHERE event_id=?1",
                [&event.event_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(err)?;
        if let Some((linked, hash)) = previous {
            if linked != project || hash != proof.hash {
                return Err(
                    "Идентификатор полученного события уже связан с другой записью.".into(),
                );
            }
            continue;
        }
        c.execute("INSERT INTO exchange_history(event_id,project_id,source_seq,payload,event_hash,signature,public_key) VALUES(?,?,?,?,?,?,?)",
            params![event.event_id,project,proof.seq,proof.payload,proof.hash,proof.signature,proof.key]).map_err(err)?;
        inserted += 1;
    }
    Ok(inserted)
}
fn read(c: &Connection, project: Option<i64>) -> R<Vec<(i64, Proof)>> {
    let mut q=c.prepare("SELECT project_id,source_seq,payload,event_hash,signature,public_key FROM exchange_history WHERE ?1 IS NULL OR project_id=?1 ORDER BY rowid").map_err(err)?;
    let rows = q
        .query_map([project], |r| {
            Ok((
                r.get(0)?,
                Proof {
                    seq: r.get(1)?,
                    payload: r.get(2)?,
                    hash: r.get(3)?,
                    signature: r.get(4)?,
                    key: r.get(5)?,
                },
            ))
        })
        .map_err(err)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(err)
}
pub fn append_summaries(
    c: &Connection,
    project: Option<i64>,
    into: &mut Vec<AuditEventSummary>,
) -> R<()> {
    let imported = read(c, project)?;
    if imported.is_empty() {
        return Ok(());
    }
    for (pid, proof) in imported {
        let e = proof.checked()?;
        into.push(AuditEventSummary {
            seq: proof.seq,
            event_id: e.event_id,
            project_id: pid,
            stage_uid: e.stage_uid,
            stage_reg_number: e.stage_reg_number,
            event_type: e.event_type,
            actor_name: e.actor_name,
            key_fingerprint: e.key_fingerprint,
            comment: e.comment,
            evidence_type: e.evidence_type,
            evidence_reference: e.evidence_reference,
            changes: e.changes,
            created_at: e.created_at,
        });
    }
    into.sort_by_cached_key(|e| {
        std::cmp::Reverse(
            chrono::DateTime::parse_from_rfc3339(&e.created_at)
                .ok()
                .map(|v| v.to_utc()),
        )
    });
    Ok(())
}
pub fn append_confirmations(
    c: &Connection,
    project: i64,
    latest: &mut HashMap<String, CompletionConfirmation>,
) -> R<()> {
    for (_, proof) in read(c, Some(project))? {
        let e = proof.checked()?;
        if e.event_type != "stage_completed" {
            continue;
        }
        let Some(stage) = e.stage_uid else { continue };
        let at = chrono::DateTime::parse_from_rfc3339(&e.created_at).map_err(err)?;
        if latest
            .get(&stage)
            .and_then(|v| chrono::DateTime::parse_from_rfc3339(&v.created_at).ok())
            .is_some_and(|local| local >= at)
        {
            continue;
        }
        latest.insert(
            stage,
            CompletionConfirmation {
                confirmer: e.actor_name,
                key_fingerprint: e.key_fingerprint,
                created_at: e.created_at,
                document_type: e.evidence_type.unwrap_or_default(),
                document_reference: e.evidence_reference.unwrap_or_default(),
                comment: e.comment,
                signature_valid: true,
            },
        );
    }
    Ok(())
}
pub fn verify_archive(c: &Connection, project: Option<i64>) -> R<(usize, Vec<String>)> {
    let foreign = read(c, project)?;
    let count = foreign.len();
    let mut errors = Vec::new();
    let mut groups = BTreeMap::<i64, Vec<Proof>>::new();
    for (id, p) in foreign {
        groups.entry(id).or_default().push(p);
    }
    for (id, mut proofs) in groups {
        // A workstation initialized from a complete file can hold an original chain prefix locally.
        let mut stmt=c.prepare("SELECT seq,payload_json,event_hash,signature,public_key FROM audit_event WHERE project_id=? ORDER BY seq").map_err(err)?;
        let rows = stmt
            .query_map([id], |r| {
                Ok(Proof {
                    seq: r.get(0)?,
                    payload: r.get(1)?,
                    hash: r.get(2)?,
                    signature: r.get(3)?,
                    key: r.get(4)?,
                })
            })
            .map_err(err)?;
        for row in rows {
            proofs.push(row.map_err(err)?)
        }
        if let Err(message) = verify_chain(&proofs) {
            errors.push(format!("Проект {id}, переданный журнал: {message}"))
        }
    }
    Ok((count, errors))
}
