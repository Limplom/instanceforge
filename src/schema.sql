CREATE TABLE IF NOT EXISTS users (
  name TEXT PRIMARY KEY,
  role TEXT NOT NULL CHECK (role IN ('admin', 'user')),
  hash TEXT NOT NULL,
  main INTEGER NOT NULL DEFAULT 0         -- 1: Hauptkonto aus der Installation, andere Admins können es nicht ändern
) STRICT;
CREATE TABLE IF NOT EXISTS looks (
  user TEXT PRIMARY KEY REFERENCES users(name) ON DELETE CASCADE,
  mode TEXT NOT NULL DEFAULT '',          -- hell, dunkel, … Leer: wie das Gerät
  color TEXT NOT NULL DEFAULT '',         -- Farbthema der Oberfläche. Leer: Standard
  lang TEXT NOT NULL DEFAULT ''           -- Sprache der Oberfläche. Leer: wie der Browser
) STRICT;
CREATE TABLE IF NOT EXISTS sessions (
  token_hash TEXT PRIMARY KEY,            -- SHA-256 des Cookies, nie das Cookie selbst
  user TEXT NOT NULL REFERENCES users(name) ON DELETE CASCADE,
  expires INTEGER NOT NULL,
  key_hash TEXT NOT NULL DEFAULT ''       -- SHA-256 des zweiten Schlüssels, siehe auth/session.rs
) STRICT;
CREATE TABLE IF NOT EXISTS twofactor (    -- nur Konten, die sie eingeschaltet haben, siehe auth/twofactor.rs
  user TEXT PRIMARY KEY REFERENCES users(name) ON DELETE CASCADE,
  secret BLOB NOT NULL,                   -- Schlüssel der App, muss lesbar sein. Nie ausgeben
  step INTEGER NOT NULL,                  -- letzter benutzter Zeitschritt, jeder gilt nur einmal
  failed INTEGER NOT NULL DEFAULT 0,      -- falsche Codes, bestimmen die nächste Sperre
  locked INTEGER NOT NULL DEFAULT 0       -- bis dahin gelten nur Notfallcodes
) STRICT;
CREATE TABLE IF NOT EXISTS recovery (
  user TEXT NOT NULL REFERENCES users(name) ON DELETE CASCADE,
  hash TEXT NOT NULL,                     -- SHA-256 eines Notfallcodes, nach Gebrauch gelöscht
  PRIMARY KEY (user, hash)
) STRICT;
CREATE TABLE IF NOT EXISTS servers (
  name TEXT PRIMARY KEY,
  spec TEXT NOT NULL                      -- model::ServerSpec als JSON
) STRICT;
CREATE TABLE IF NOT EXISTS access (
  user TEXT NOT NULL REFERENCES users(name) ON DELETE CASCADE,
  server TEXT NOT NULL REFERENCES servers(name) ON DELETE CASCADE,
  rights TEXT NOT NULL DEFAULT '',        -- Schlüssel aus auth/rights.rs mit Leerzeichen getrennt, leer: nur sehen
  PRIMARY KEY (user, server)
) STRICT;
CREATE TABLE IF NOT EXISTS audit (
  id INTEGER PRIMARY KEY,
  t INTEGER NOT NULL,
  user TEXT NOT NULL,                     -- bewusst ohne Fremdschlüssel: Einträge überleben gelöschte Benutzer und Server
  server TEXT NOT NULL DEFAULT '',
  what TEXT NOT NULL,
  error TEXT NOT NULL DEFAULT '',
  n INTEGER NOT NULL DEFAULT 1,           -- so oft kam dieser Eintrag vor, zuletzt um `last`
  last INTEGER NOT NULL DEFAULT 0,
  kind INTEGER NOT NULL DEFAULT 1         -- Art, siehe audit.rs
) STRICT;
CREATE INDEX IF NOT EXISTS audit_server ON audit(server, id);
CREATE TABLE IF NOT EXISTS curseforge (
  user TEXT PRIMARY KEY REFERENCES users(name) ON DELETE CASCADE,
  key TEXT NOT NULL                       -- API-Schlüssel dieses Profils, geht nur an api.curseforge.com
) STRICT;
