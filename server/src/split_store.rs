//! The writable connection uses SQLite's rollback journal across two local files.
//! Project events keep a foreign key to the signer ID. PIN-protected keys and
//! the signed profile history exist only in the attached directory database.
use crate::{backup, production::ProductionDb, vault};
use rusqlite::{Connection, OpenFlags};
use std::{path::Path, sync::Mutex};

pub(crate) fn attached(c: &Connection) -> rusqlite::Result<bool> {
    c.query_row("SELECT EXISTS(SELECT 1 FROM pragma_database_list WHERE name='profiles')", [], |r| r.get(0))
}

fn paired(c: &Connection) -> rusqlite::Result<bool> {
    c.query_row("SELECT EXISTS(SELECT 1 FROM main.sqlite_schema WHERE name='store_pair')", [], |r| r.get(0))
}

pub fn open(path: &Path) -> Result<ProductionDb, String> {
    let folder = path.parent().ok_or("Нет папки данных")?;
    let profiles = folder.join("users.db");
    let backups = folder.join("backups");
    vault::check_store_marker(path)?;
    vault::migrate_plain(path)?;
    let mut c = vault::open(path, OpenFlags::default())?;
    let existing = paired(&c).map_err(|e| e.to_string())?;
    if existing && !profiles.is_file() {
        return Err("Отсутствует users.db. Восстановите согласованную пару файлов из копии.".into());
    }
    if !existing {
        drop(c);
        let db = ProductionDb::open(path).map_err(|e| e.to_string())?;
        c = db.conn.into_inner().map_err(|_| "База занята")?;
        let occupied: bool = c.query_row("SELECT EXISTS(SELECT 1 FROM audit_user) OR EXISTS(SELECT 1 FROM production_cycle)", [], |r| r.get(0)).map_err(|e|e.to_string())?;
        if occupied {
            backup::create_backup_from_connection(&c, &backups, "before-migration", true)?;
        }
    }
    vault::attach_profiles(&c, &profiles)?;
    configure(&mut c, existing).map_err(|e|format!("Не удалось подключить файлы проектов и пользователей: {e}"))?;
    Ok(ProductionDb {conn: Mutex::new(c), backup_dir: Some(backups)})
}

fn configure(c: &mut Connection, existing: bool) -> rusqlite::Result<()> {
    c.execute_batch("PRAGMA main.journal_mode=DELETE; PRAGMA profiles.journal_mode=DELETE;
        PRAGMA main.synchronous=FULL; PRAGMA profiles.synchronous=FULL;
        PRAGMA main.secure_delete=ON; PRAGMA foreign_keys=ON;")?;
    if !existing {
        let occupied: bool = c.query_row("SELECT EXISTS(SELECT 1 FROM profiles.sqlite_schema WHERE name NOT LIKE 'sqlite_%')", [], |r| r.get(0))?;
        if occupied {return Err(rusqlite::Error::InvalidQuery);}
        // Use the application's current canonical schema; never execute uploaded SQL.
        let schema = Connection::open_in_memory()?;
        crate::production::initialize_schema(&schema).map_err(|_|rusqlite::Error::InvalidQuery)?;
        c.execute_batch("PRAGMA foreign_keys=OFF")?;
        let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        for table in ["audit_user", "audit_user_change"] {
            let sql: String = schema.query_row("SELECT sql FROM sqlite_schema WHERE name=?", [table], |r|r.get(0))?;
            let ddl = sql.replacen("CREATE TABLE ", "CREATE TABLE profiles.", 1);
            tx.execute_batch(&ddl)?;
            let mut fields=schema.prepare("SELECT name FROM pragma_table_info(?) ORDER BY cid")?;
            let names=fields.query_map([table],|r|r.get::<_,String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?.join(",");
            tx.execute_batch(&format!("INSERT INTO profiles.{table} ({names}) SELECT {names} FROM main.{table}"))?;
        }
        tx.execute_batch("CREATE INDEX profiles.idx_audit_user_change_target ON audit_user_change(target_user_id,seq);
            DELETE FROM profiles.sqlite_sequence;
            INSERT INTO profiles.sqlite_sequence SELECT name,seq FROM main.sqlite_sequence WHERE name IN ('audit_user','audit_user_change');
            DROP TABLE main.audit_user_change;
            ALTER TABLE main.audit_user RENAME TO project_signer;
            CREATE TABLE main.signer_ids(id INTEGER PRIMARY KEY, fingerprint TEXT NOT NULL UNIQUE);
            INSERT INTO main.signer_ids SELECT id,key_fingerprint FROM main.project_signer;
            DROP TABLE main.project_signer;
            ALTER TABLE main.signer_ids RENAME TO project_signer;
            CREATE TABLE main.store_pair(id TEXT PRIMARY KEY);
            CREATE TABLE profiles.store_pair(id TEXT PRIMARY KEY);
            INSERT INTO main.store_pair VALUES(lower(hex(randomblob(16))));
            INSERT INTO profiles.store_pair SELECT id FROM main.store_pair;")?;
        verify(&tx)?;
        tx.commit()?;
        c.execute_batch("PRAGMA foreign_keys=ON")?;
    }
    verify(c)?;
    c.execute_batch("CREATE TEMP TRIGGER profile_registered AFTER INSERT ON profiles.audit_user
        BEGIN INSERT INTO project_signer VALUES(NEW.id,NEW.key_fingerprint); END;
        CREATE TEMP TRIGGER profile_removed AFTER DELETE ON profiles.audit_user
        BEGIN DELETE FROM project_signer WHERE id=OLD.id; END;")?;
    Ok(())
}

fn verify(c: &Connection) -> rusqlite::Result<()> {
    let ok: bool = c.query_row("SELECT (SELECT count(*) FROM main.store_pair)=1
        AND (SELECT count(*) FROM profiles.store_pair)=1
        AND (SELECT id FROM main.store_pair)=(SELECT id FROM profiles.store_pair)
        AND NOT EXISTS(SELECT id,fingerprint FROM main.project_signer EXCEPT SELECT id,key_fingerprint FROM profiles.audit_user)
        AND NOT EXISTS(SELECT id,key_fingerprint FROM profiles.audit_user EXCEPT SELECT id,fingerprint FROM main.project_signer)", [], |r|r.get(0))?;
    for schema in ["main","profiles"] {
        if c.prepare(&format!("PRAGMA {schema}.foreign_key_check"))?.exists([])? {return Err(rusqlite::Error::InvalidQuery);}
    }
    if ok {Ok(())} else {Err(rusqlite::Error::InvalidQuery)}
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audit::{CreateAuditUserInput,user_administration::UpdateUserInput,user_administration::UserState};

    #[test]
    fn migration_restart_and_complete_backup_preserve_identity_and_projects() {
        let dir=tempfile::tempdir().unwrap();
        let path=dir.path().join("production-cycle.db");
        let old=ProductionDb::open(&path).unwrap();
        let create=CreateAuditUserInput{display_name:"Тестовый профиль".into(),enterprise:"Завод А".into(),pin:"581920".into(),role:None,is_admin:true,admin_user_id:None,admin_pin:None};
        let owner=old.create_audit_user(create).unwrap();
        drop(old);
        let db=open(&path).unwrap();
        let checked=db.authorize_user(owner.id,"581920").unwrap();
        assert_eq!(checked.enterprise,"Завод А");
        assert_eq!(checked.key_fingerprint,owner.key_fingerprint);
        {
            let c=db.conn.lock().unwrap();
            assert!(!c.query_row("SELECT EXISTS(SELECT 1 FROM main.sqlite_schema WHERE name IN ('audit_user','audit_user_change'))",[],|r|r.get::<_,bool>(0)).unwrap());
            assert!(!c.query_row("SELECT EXISTS(SELECT 1 FROM profiles.sqlite_schema WHERE name='production_stage')",[],|r|r.get::<_,bool>(0)).unwrap());
        }
        crate::ui_preferences::claim_onboarding(&db,&owner.key_fingerprint).unwrap();
        let backup=db.create_backup_as_admin(owner.id,"581920").unwrap();
        db.update_audit_user(UpdateUserInput{enterprise:Some("Завод Б".into()),expected_enterprise:Some("Завод А".into()),target_user_id:owner.id,display_name:owner.display_name.clone(),role:"admin".into(),active:true,expected:UserState::from(&checked),admin_user_id:owner.id,admin_pin:"581920".into(),comment:"Перевод".into()}).unwrap();
        drop(db);
        let db=open(&path).unwrap();
        assert_eq!(db.authorize_user(owner.id,"581920").unwrap().enterprise,"Завод Б");
        db.restore_backup_as_admin(&backup.file_name,owner.id,"581920").unwrap();
        assert_eq!(db.authorize_user(owner.id,"581920").unwrap().enterprise,"Завод А");
        assert!(!crate::ui_preferences::claim_onboarding(&db,&owner.key_fingerprint).unwrap());
        drop(db);
        std::fs::rename(dir.path().join("users.db"),dir.path().join("shelved.db")).unwrap();
        assert!(open(&path).is_err());
    }

    #[test]
    #[ignore = "requires a local copy of a legacy production database"]
    fn check_external_migration() {
        let source=std::env::var("CYCLE_TEST_LEGACY").unwrap();
        let dir=tempfile::tempdir().unwrap();
        let dest=dir.path().join("production-cycle.db");
        std::fs::copy(source,&dest).unwrap();
        let old=ProductionDb::open(&dest).unwrap();
        let before=crate::exchange_database::Image::read(&old.conn.lock().unwrap()).unwrap();
        drop(old);
        let db=open(&dest).unwrap();
        let migrated=crate::exchange_database::Image::read(&db.conn.lock().unwrap()).unwrap();
        assert_eq!(migrated.digest().unwrap(),before.digest().unwrap());
        let copy=db.create_backup("manual").unwrap();
        let backup=vault::read(&dir.path().join("backups").join(copy.file_name)).unwrap();
        assert_eq!(crate::exchange_database::Image::read(&backup).unwrap().digest().unwrap(),before.digest().unwrap());
        println!("profiles={} projects={} stages={} events={}",before.profile_count(),before.project_count(),before.stage_count(),before.event_count());
    }
}
