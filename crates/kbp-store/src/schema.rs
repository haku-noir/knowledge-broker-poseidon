//! 表の定義。値の範囲、参照の整合、書き換えの禁止を、DBでも守る。
//!
//! 操作、文章、担当は互いに指し合うので、外部キーは確定のときに確かめる。種類で指す先が変わる列は、
//! 種類ごとの計算列に外部キーを付ける。対象は、`Obj` の書き方の文字で持つ。

/// 行を消せず、同じ番号の行を入れ直せない表と、その番号の列
const KEPT: [(&str, &str); 4] = [
    ("operations", "op_id"),
    ("texts", "id"),
    ("actors", "id"),
    ("events", "seq"),
];

const TABLES: &str = "
CREATE TABLE meta(
  one            INTEGER PRIMARY KEY CHECK (one = 1),
  space          TEXT NOT NULL CHECK (length(space) > 0),
  schema_version INTEGER NOT NULL CHECK (schema_version >= 1),
  generation     TEXT NOT NULL
                 CHECK (length(generation) = 26 AND generation NOT GLOB '*[^0-9A-HJKMNP-TV-Z]*'),
  automation     TEXT REFERENCES actors DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TABLE operations(
  op_id   TEXT PRIMARY KEY CHECK (length(op_id) = 26),
  name    TEXT NOT NULL,
  who     BLOB NOT NULL CHECK (length(who) = 32),
  input   BLOB CHECK (length(input) = 32),
  reply   TEXT NOT NULL CHECK (json_valid(reply)),
  by_kind TEXT CHECK (by_kind IN ('wmh', 'name', 'thread')),
  by_id   TEXT CHECK (length(by_id) = 26),
  channel TEXT NOT NULL CHECK (channel IN ('cli', 'screen')),
  source  TEXT CHECK (source NOT GLOB '*[^a-zA-Z0-9:/#=-]*'),
  at      INTEGER NOT NULL CHECK (at >= 0),
  by_name TEXT AS (CASE by_kind WHEN 'name' THEN by_id END)
          REFERENCES actors DEFERRABLE INITIALLY DEFERRED,
  CHECK ((by_kind IS NULL) = (by_id IS NULL))
) STRICT;

CREATE TABLE texts(
  id       TEXT PRIMARY KEY CHECK (length(id) = 26),
  obj      TEXT NOT NULL CHECK (obj GLOB 'actor/*'),
  field    TEXT NOT NULL CHECK (field = 'name'),
  body     TEXT NOT NULL,
  erasures INTEGER NOT NULL DEFAULT 0 CHECK (erasures >= 0),
  op_id    TEXT NOT NULL REFERENCES operations DEFERRABLE INITIALLY DEFERRED,
  actor    TEXT AS (CASE WHEN obj GLOB 'actor/*' THEN substr(obj, 7) END)
           REFERENCES actors DEFERRABLE INITIALLY DEFERRED,
  UNIQUE (id, actor)
) STRICT;

CREATE TABLE actors(
  id        TEXT PRIMARY KEY CHECK (length(id) = 26),
  home      TEXT NOT NULL CHECK (home IN ('wmh', 'kbp')),
  kind      TEXT NOT NULL CHECK (kind IN ('person', 'agent', 'automation')),
  name_text TEXT UNIQUE,
  linked_to TEXT UNIQUE REFERENCES actors DEFERRABLE INITIALLY DEFERRED,
  op_id     TEXT NOT NULL REFERENCES operations DEFERRABLE INITIALLY DEFERRED,
  CHECK ((home = 'kbp') = (name_text IS NOT NULL)),
  FOREIGN KEY (name_text, id) REFERENCES texts(id, actor) DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TABLE events(
  seq    INTEGER PRIMARY KEY CHECK (seq >= 1),
  kind   TEXT NOT NULL,
  obj    TEXT NOT NULL CHECK (obj GLOB 'actor/*'),
  source TEXT CHECK (source NOT GLOB '*[^a-zA-Z0-9:/#=-]*'),
  op_id  TEXT NOT NULL REFERENCES operations DEFERRABLE INITIALLY DEFERRED,
  actor  TEXT AS (CASE WHEN obj GLOB 'actor/*' THEN substr(obj, 7) END)
         REFERENCES actors DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TRIGGER events_fixed BEFORE UPDATE ON events
BEGIN SELECT RAISE(ABORT, '足すだけの表'); END;
CREATE TRIGGER operations_fixed
BEFORE UPDATE OF op_id, name, who, reply, by_kind, by_id, channel, source, at ON operations
BEGIN SELECT RAISE(ABORT, '書き換えられない列'); END;
CREATE TRIGGER operations_input BEFORE UPDATE OF input ON operations WHEN NEW.input IS NOT NULL
BEGIN SELECT RAISE(ABORT, '消去のほかは書き換えられない'); END;
CREATE TRIGGER texts_fixed BEFORE UPDATE OF id, obj, field, op_id ON texts
BEGIN SELECT RAISE(ABORT, '書き換えられない列'); END;
CREATE TRIGGER texts_erased BEFORE UPDATE OF body, erasures ON texts
WHEN NEW.erasures <> OLD.erasures + 1 OR instr(NEW.body, '［消去］') = 0 OR NEW.body = OLD.body
BEGIN SELECT RAISE(ABORT, '消去のほかは書き換えられない'); END;
CREATE TRIGGER actors_fixed BEFORE UPDATE OF id, home, kind, name_text, op_id ON actors
BEGIN SELECT RAISE(ABORT, '書き換えられない列'); END;
CREATE TRIGGER actors_name BEFORE INSERT ON actors WHEN NEW.linked_to IS NOT NULL
  OR (NEW.name_text IS NOT NULL AND NOT EXISTS (SELECT 1 FROM texts WHERE id = NEW.name_text))
  OR EXISTS (
  SELECT 1 FROM texts AS new JOIN texts AS old ON old.body = new.body AND old.erasures = 0
                             JOIN actors ON actors.name_text = old.id
  WHERE new.id = NEW.name_text)
BEGIN SELECT RAISE(ABORT, '同じ名前か、名前の文章がまだないか、結んだ形の担当は足せない'); END;
CREATE TRIGGER actors_link BEFORE UPDATE OF linked_to ON actors
WHEN OLD.linked_to IS NOT NULL OR OLD.home <> 'kbp'
  OR EXISTS (SELECT 1 FROM actors WHERE linked_to = NEW.linked_to)
  OR NOT EXISTS (SELECT 1 FROM actors
                 WHERE id = NEW.linked_to AND home = 'wmh' AND kind = OLD.kind)
BEGIN SELECT RAISE(ABORT, '結べない担当'); END;
CREATE TRIGGER meta_automation BEFORE UPDATE OF automation ON meta
WHEN OLD.automation IS NOT NULL
  OR NOT EXISTS (SELECT 1 FROM actors
                 WHERE id = NEW.automation AND home = 'wmh' AND kind = 'automation')
BEGIN SELECT RAISE(ABORT, '自動処理の担当にできない'); END;
";

/// 全部の表を作るSQL
pub(crate) fn schema() -> String {
    let mut sql = TABLES.to_owned();
    for (table, key) in KEPT {
        // `INSERT OR REPLACE` は、DELETE のトリガを動かさずに行を消すので、入れる前に断る
        sql += &format!(
            "CREATE TRIGGER {table}_kept BEFORE DELETE ON {table}
             BEGIN SELECT RAISE(ABORT, '消せない表'); END;
             CREATE TRIGGER {table}_once BEFORE INSERT ON {table}
             WHEN EXISTS (SELECT 1 FROM {table} WHERE {key} = NEW.{key})
             BEGIN SELECT RAISE(ABORT, '使った番号'); END;\n"
        );
    }
    sql
}
