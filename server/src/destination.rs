//! A duplicate is a decision for the administrator. Listing candidates grants no
//! write capability. Recompute eligibility and the selected revision in the
//! transaction on every preview and commit. Never carry this choice into bulk sync.
use super::*;

pub(super) fn resolve(
    db: &Connection, source: &Entry, incoming: &ProductionSnapshot,
    local: &[Entry], linked: &BTreeSet<i64>, history_owners: &BTreeSet<i64>,
    requested: Option<i64>, file: &str, admin: i64, fields: &[String],
    proofs: &[audit::transfer_history::Proof],
) -> R<(Value, Vec<Write>)> {
    let name_key = key(source);
    let related = |p: &&Entry| key(p) == name_key || linked.contains(&p.id);
    let removed = local.iter().filter(related).filter(|p| p.removed).count();
    let active: Vec<_> = local.iter().filter(related).filter(|p| !p.removed).collect();
    let again = "Состав подходящих карточек изменился. Повторите проверку проекта.";
    if active.is_empty() {
        if requested.is_some() { return Err(again.into()) }
        let archived:Vec<_>=local.iter().filter(related).collect();
        return recovery::preview(source,incoming,&archived,history_owners,file,admin,fields,proofs)
    }
    let source_done = done_count(incoming);
    let other_active = |id| active.iter().any(|p| p.id!=id && history_owners.contains(&p.id));
    let separate_history = |id| history_owners.iter().any(|owner| *owner != id);
    if let Some(id) = requested {
        let d = active.iter().copied().find(|d| d.id == id).ok_or(again)?;
        let current = snapshot(db, id)?;
        // Proofs already assigned to another record must stay in that record.
        // Explicit field corrections are local, signed and recorded with the
        // original file digest. Never splice audit chains or copy a foreign GUID.
        let separate = separate_history(id);
        let (mut result, writes) = review::compare(source, incoming, d, current, file, admin, fields,
            if separate { Vec::new() } else { proofs.to_vec() }, separate, other_active(id))?;
        let group: Vec<_> = active.iter().map(|p| (p.id, &p.guid)).collect();
        let decision = hash(&bytes(&("manual-destination-v1", &result["token"], id, group,
            removed, linked, history_owners))?);
        result["token"] = json!(decision);
        result["singleProject"]["chosenTarget"] = json!(id);
        return Ok((result, writes))
    }
    if !fields.is_empty() { return Err(again.into()) }
    let mut candidates = vec![];
    for &d in &active {
        let current = snapshot(db, d.id)?;
        let (report, _) = review::compare(source, incoming, d, current, file, admin, &[],
            Vec::new(), separate_history(d.id), other_active(d.id))?;
        let info = &report["singleProject"];
        candidates.push(json!({
            "id": d.id, "name": d.name, "order": d.order, "updated": d.time,
            "enterprise": info["enterprise"], "deadline": info["targetDeadline"],
            "start": info["targetStart"], "stages": info["targetStages"], "done": info["targetDone"],
            "matched": info["matched"], "availableDone": info["availableDone"],
            "historySeparate": info["historySeparate"]
        }));
    }
    Ok((json!({
        "canApply": false, "sourceTime": source.time,
        "summary": {"sourceDone":source_done},
        "singleProject": {
            "id":source.id, "name":source.name, "order":source.order, "stages":incoming.stages.len(),
            "sourceEnterprise":incoming.project.enterprise, "sourceDeadline":incoming.project.deadline,
            "needsTarget":true, "candidates":candidates, "removedMatches":removed
        }
    }), vec![]))
}
