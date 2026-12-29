use rusqlite::{Connection, OpenFlags};
use std::{path::Path, sync::{Mutex, MutexGuard}};

/// SQLite-Datenbank. Abfragen sind kurz, deshalb reicht eine Verbindung hinter einem Mutex.
/// Den Guard nie über ein `.await` halten.
pub struct Db(Mutex<Connection>);

impl Db {
    pub fn open(path: &Path) -> rusqlite::Result<Self> { Self::init(Connection::open(path)?) }
    /// Legt keine neue an. Das Panel darf dabei laufen.
    pub fn open_existing(path: &Path) -> rusqlite::Result<Self> { Self::init(Connection::open_with_flags(path, OpenFlags::default() & !OpenFlags::SQLITE_OPEN_CREATE)?) }
    fn init(mut c: Connection) -> rusqlite::Result<Self> {
        c.pragma_update(None, "journal_mode", "WAL")?;
        c.pragma_update(None, "foreign_keys", true)?;
        c.execute_batch(include_str!("schema.sql"))?;
        // Datenbanken von früher: Zugewiesene Benutzer behalten genau das, was sie ohne einzelne Rechte durften
        if !c.column_exists(None, "access", "rights")? {
            c.execute_batch("BEGIN; ALTER TABLE access ADD COLUMN rights TEXT NOT NULL DEFAULT ''; UPDATE access SET rights = 'start stop restart console'; COMMIT;")?;
        }
        // Das Hauptkonto heißt seit jeher `admin` und ist das älteste. Hat ihm jemand die Rechte genommen, bekommt es sie zurück.
        // Gibt es dieses Konto nicht mehr, wird es der älteste Admin
        if !c.column_exists(None, "users", "main")? {
            c.execute_batch("BEGIN; ALTER TABLE users ADD COLUMN main INTEGER NOT NULL DEFAULT 0;
                UPDATE users SET main = 1, role = 'admin' WHERE name = 'admin' AND rowid = (SELECT min(rowid) FROM users);
                UPDATE users SET main = 1 WHERE NOT EXISTS (SELECT 1 FROM users WHERE main = 1) AND rowid = (SELECT min(rowid) FROM users WHERE role = 'admin'); COMMIT;")?;
        }
        // Sitzungen von früher haben keinen zweiten Schlüssel: einmal neu anmelden
        if !c.column_exists(None, "sessions", "key_hash")? {
            c.execute_batch("BEGIN; DELETE FROM sessions; ALTER TABLE sessions ADD COLUMN key_hash TEXT NOT NULL DEFAULT ''; COMMIT;")?;
        }
        crate::audit::prepare(&mut c)?;
        Ok(Self(Mutex::new(c)))
    }
    pub fn lock(&self) -> MutexGuard<'_, Connection> { self.0.lock().unwrap_or_else(|e| e.into_inner()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_databases_get_a_main_account() {
        for (users, want) in [
            ("('admin', 'user', 'x'), ('eva', 'admin', 'x')", "admin"), // herabgestuft: bekommt die Rechte zurück
            ("('kim', 'user', 'x'), ('eva', 'admin', 'x'), ('admin', 'user', 'x')", "eva"), // späteres Konto gleichen Namens
        ] {
            let dir = crate::files::TestDir::new();
            let path = dir.0.join("panel.db");
            Connection::open(&path).unwrap().execute_batch(&format!("CREATE TABLE users (name TEXT PRIMARY KEY, role TEXT NOT NULL CHECK (role IN ('admin', 'user')), hash TEXT NOT NULL) STRICT; INSERT INTO users VALUES {users};")).unwrap();
            for _ in 0..2 {
                let db = Db::open(&path).unwrap();
                let c = db.lock();
                let main: Vec<(String, String)> = c.prepare("SELECT name, role FROM users WHERE main = 1").unwrap().query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().collect::<rusqlite::Result<_>>().unwrap();
                assert_eq!(main, [(want.to_owned(), "admin".to_owned())]);
                assert_eq!(c.query_row("SELECT role FROM users WHERE name = 'admin'", [], |r| r.get::<_, String>(0)).unwrap(), if want == "admin" { "admin" } else { "user" });
            }
        }
    }

    #[test]
    fn old_activity_logs_survive() {
        let dir = crate::files::TestDir::new();
        let path = dir.0.join("panel.db");
        Connection::open(&path).unwrap().execute_batch(
            "CREATE TABLE audit (id INTEGER PRIMARY KEY, t INTEGER NOT NULL, user TEXT NOT NULL, server TEXT NOT NULL DEFAULT '', what TEXT NOT NULL, error TEXT NOT NULL DEFAULT '') STRICT;
             INSERT INTO audit (id, t, user, what, error) VALUES (7, 5, 'kim', 'Server gestartet', ''), (8, 6, 'kim', 'Server gelöscht', ''), (9, 7, 'kim', 'Server gelöscht', 'Nein'), (10, 8, 'kim', 'Am Panel angemeldet', 'falsch');",
        ).unwrap();
        for _ in 0..2 {
            let db = Db::open(&path).unwrap();
            let c = db.lock();
            let rows: Vec<(i64, i64, i64)> = c.prepare("SELECT id, n, kind FROM audit ORDER BY id").unwrap().query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap().collect::<rusqlite::Result<_>>().unwrap();
            assert_eq!(rows, [(7, 1, 0), (8, 1, 1), (9, 1, 3), (10, 1, 2)]);
            assert_eq!(c.query_row("SELECT sum(n) FROM audit_days", [], |r| r.get::<_, i64>(0)).unwrap(), 4);
        }
    }

    #[test]
    fn old_assignments_keep_their_rights() {
        let dir = crate::files::TestDir::new();
        let path = dir.0.join("panel.db");
        {
            // Stand vor den einzelnen Rechten
            let c = Connection::open(&path).unwrap();
            c.execute_batch(
                "CREATE TABLE users (name TEXT PRIMARY KEY, role TEXT NOT NULL CHECK (role IN ('admin', 'user')), hash TEXT NOT NULL) STRICT;
                 CREATE TABLE servers (name TEXT PRIMARY KEY, spec TEXT NOT NULL) STRICT;
                 CREATE TABLE access (
                   user TEXT NOT NULL REFERENCES users(name) ON DELETE CASCADE,
                   server TEXT NOT NULL REFERENCES servers(name) ON DELETE CASCADE,
                   PRIMARY KEY (user, server)
                 ) STRICT;
                 INSERT INTO users VALUES ('kim', 'user', 'x'), ('lena', 'user', 'x');
                 INSERT INTO servers VALUES ('mc', '{}'), ('gmod', '{}');
                 INSERT INTO access VALUES ('kim', 'mc'), ('kim', 'gmod');",
            ).unwrap();
        }
        let rights = |db: &Db| {
            let c = db.lock();
            let mut q = c.prepare("SELECT user, server, rights FROM access ORDER BY user, server").unwrap();
            q.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap().collect::<rusqlite::Result<Vec<(String, String, String)>>>().unwrap()
        };
        let row = |user: &str, server: &str, rights: &str| (user.to_owned(), server.to_owned(), rights.to_owned());
        let old = "start stop restart console";
        let db = Db::open(&path).unwrap();
        assert_eq!(rights(&db), [row("kim", "gmod", old), row("kim", "mc", old)]);
        db.lock().execute_batch("UPDATE access SET rights = 'start' WHERE server = 'mc'; INSERT INTO access (user, server) VALUES ('lena', 'mc');").unwrap();
        drop(db);
        // Nur beim ersten Mal: Ein Neustart des Panels gibt nichts zurück
        let db = Db::open(&path).unwrap();
        assert_eq!(rights(&db), [row("kim", "gmod", old), row("kim", "mc", "start"), row("lena", "mc", "")]);
        db.lock().execute("DELETE FROM servers WHERE name = 'mc'", []).unwrap();
        assert_eq!(rights(&db).len(), 1, "Zuweisungen hängen weiter am Server");
    }
}
