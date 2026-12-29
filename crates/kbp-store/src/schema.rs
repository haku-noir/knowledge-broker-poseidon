//! 表の定義。値の範囲、参照の整合、書き換えの禁止を、DBでも守る。
//!
//! 操作、文章、担当は互いに指し合うので、外部キーは確定のときに確かめる。種類で指す先が変わる列は、
//! 種類ごとの計算列に外部キーを付ける。対象は、`Obj` の書き方の文字で持つ。

/// 行を消せず、同じ番号の行を入れ直せない表と、その番号の列
const KEPT: [(&str, &str); 40] = [
    ("operations", "op_id"),
    ("texts", "id"),
    ("actors", "id"),
    ("events", "seq"),
    ("scopes", "key"),
    ("basis", "(item, source)"),
    ("scope_changes", "(op_id, key)"),
    ("copies", "op_id"),
    ("entries", "id"),
    ("entry_results", "(entry, n)"),
    ("knowledge", "id"),
    ("knowledge_versions", "(id, version)"),
    ("version_works", "(id, version, n)"),
    ("version_words", "(id, version, kind, n)"),
    ("version_exceptions", "(id, version, n)"),
    ("relations", "id"),
    ("evidence", "id"),
    ("proposals", "id"),
    ("proposal_versions", "(id, version)"),
    ("proposal_texts", "(id, version, field, n)"),
    ("proposal_evidence", "(id, version, act, n)"),
    ("proposal_relations", "(id, version, act, n)"),
    ("decisions", "id"),
    ("decision_reviews", "decision"),
    ("decision_causes", "(decision, n)"),
    ("review_marks", "(knowledge, n)"),
    ("touches", "(obj, rev, cause)"),
    ("work_words", "(work, n)"),
    ("topic_words", "(proposal, version, n)"),
    ("examples", "id"),
    ("source_versions", "(id, version)"),
    ("source_toc", "(id, version, n)"),
    ("source_files", "(id, version, n)"),
    ("refs", "(obj, role, n)"),
    ("collections", "id"),
    ("collection_versions", "(id, version)"),
    ("collection_rules", "(id, version, n)"),
    ("documents", "id"),
    ("document_commits", "(document, commit_id)"),
    ("record_versions", "(record, version)"),
];

/// 版か更新番号を持つ列と、`numbers` の鍵、番号。鍵が空の行には、番号がない。
///
/// `meta` の `number` より大きい番号の行と、その対象でもう使った番号の行は、書けない。書けば、`numbers` が
/// 進む。番号を使うには `after::use_number` を通るしかなく、そこから上限が効く（KBP-33）。版の番号は、
/// 値を持つどの種類でも `scopes` の鍵に付くので、種類を足しても、ここは変わらない。更新番号を持つ表を
/// 足すときは、ここに1行を足す。控えから戻すときの引き継ぎは、`numbers` の全部の行に効く
const NUMBERED: [(&str, &str, &str, &str); 4] = [
    (
        "scopes",
        "key",
        "CASE WHEN NEW.key GLOB 'kbp:*@*' THEN substr(NEW.key, 1, instr(NEW.key, '@')) END",
        "CAST(substr(NEW.key, instr(NEW.key, '@') + 1) AS INTEGER)",
    ),
    ("entries", "rev", "'kbp:entry/' || NEW.id", "NEW.rev"),
    ("knowledge", "rev", "'kbp:knowledge/' || NEW.id", "NEW.rev"),
    ("proposals", "rev", "'kbp:proposal/' || NEW.id", "NEW.rev"),
];

/// 版の一部になる表と、その版の表。どちらも `id` と `version` で指す。版の行を書いた後は、足せない
const PARTS: [(&str, &str); 9] = [
    ("version_works", "knowledge_versions"),
    ("version_words", "knowledge_versions"),
    ("version_exceptions", "knowledge_versions"),
    ("source_toc", "source_versions"),
    ("source_files", "source_versions"),
    ("proposal_texts", "proposal_versions"),
    ("proposal_evidence", "proposal_versions"),
    ("proposal_relations", "proposal_versions"),
    ("collection_rules", "collection_versions"),
];

/// 書いた後は、まったく変えられない表
const FIXED: [&str; 24] = [
    "entry_results",
    "knowledge_versions",
    "version_works",
    "version_words",
    "version_exceptions",
    "source_versions",
    "source_toc",
    "proposal_versions",
    "proposal_texts",
    "proposal_evidence",
    "proposal_relations",
    "decisions",
    "decision_reviews",
    "decision_causes",
    "touches",
    "basis",
    "refs",
    "scope_changes",
    "events",
    "collections",
    "collection_versions",
    "collection_rules",
    "documents",
    "document_commits",
];

/// 更新番号のある表、`numbers` の鍵の始まり、番号と一緒にだけ変えられる列
const REVISED: [(&str, &str, &str); 3] = [
    ("entries", "kbp:entry/", "rev, changed"),
    (
        "knowledge",
        "kbp:knowledge/",
        "rev, changed, state, replaced_by",
    ),
    ("proposals", "kbp:proposal/", "rev, changed, state"),
];

const TABLES: &str = "
CREATE TABLE meta(
  one            INTEGER PRIMARY KEY CHECK (one = 1),
  space          TEXT NOT NULL CHECK (length(space) > 0),
  schema_version INTEGER NOT NULL CHECK (schema_version >= 1),
  generation     TEXT NOT NULL
                 CHECK (length(generation) = 26 AND generation NOT GLOB '*[^0-9A-HJKMNP-TV-Z]*'),
  -- WMHを読む自動処理の担当と、それを決めた操作
  automation     TEXT REFERENCES actors DEFERRABLE INITIALLY DEFERRED,
  automation_op  TEXT REFERENCES operations DEFERRABLE INITIALLY DEFERRED,
  -- KBPのものに使った最も大きい番号と、控えの後の記録で、ディスクに届いたと確かめた所まで
  number         INTEGER NOT NULL DEFAULT 0 CHECK (number BETWEEN 0 AND 9007199254740991),
  -- `numbers` にない対象では、ここまでの番号を、もう使ったものとする。控えから戻したときに決める
  floor          INTEGER NOT NULL DEFAULT 0 CHECK (floor BETWEEN 0 AND number),
  note_limit     INTEGER NOT NULL DEFAULT 0 CHECK (note_limit BETWEEN 0 AND 9007199254740991),
  note_id        TEXT CHECK (length(note_id) = 26),
  note_n         INTEGER CHECK (note_n >= 1),
  note_chain     TEXT CHECK (length(note_chain) = 32),
  -- DBに反映していない行の始めの位置。このDBが覚えていなかった行が見つかってから、控えから戻し終える
  -- まで残す。なければ空
  note_gap       INTEGER CHECK (note_gap >= 1),
  -- 記録を始めた回数と、前の記録が失われたことを、まだ知らせていないか
  note_starts    INTEGER NOT NULL DEFAULT 0 CHECK (note_starts >= 0),
  note_lost      INTEGER NOT NULL DEFAULT 0 CHECK (note_lost IN (0, 1)),
  CHECK ((note_id IS NULL) = (note_n IS NULL) AND (note_id IS NULL) = (note_chain IS NULL))
) STRICT;

-- 対象ごとの、最後に使った番号。版の番号の鍵は `<対象>@`、更新番号の鍵は対象のまま。番号のある行を書くと、
-- 進む。控えから戻して対象ごと失われても、ここには残す
CREATE TABLE numbers(
  key  TEXT PRIMARY KEY CHECK (key GLOB 'kbp:*/*'),
  last INTEGER NOT NULL CHECK (last BETWEEN 1 AND 9007199254740991)
) STRICT, WITHOUT ROWID;

-- 控えの後の記録に、まだ書けていないもの
CREATE TABLE unwritten(
  op_id     TEXT PRIMARY KEY REFERENCES operations DEFERRABLE INITIALLY DEFERRED,
  tightened TEXT NOT NULL CHECK (json_valid(tightened)),
  redacted  TEXT NOT NULL DEFAULT '[]' CHECK (json_valid(redacted)),
  copies    TEXT NOT NULL DEFAULT '[]' CHECK (json_valid(copies)),
  -- 済んだ消去。確定した後に、それだけの行として足す
  erased    TEXT CHECK (json_valid(erased))
) STRICT;

-- 控えの中で、まだ直していない文章と、直した後の本文、何回目の消去か。本文がなければ、全体を消す
CREATE TABLE erasing(
  text     TEXT PRIMARY KEY CHECK (length(text) = 26),
  erasures INTEGER NOT NULL CHECK (erasures >= 1),
  body     TEXT
) STRICT;
-- 控えの台帳の中で、まだ直していない写しのファイルと、消した後の照合値と大きさ、何回目の消去か
CREATE TABLE copying(
  file     TEXT PRIMARY KEY,
  erasures INTEGER NOT NULL CHECK (erasures >= 1),
  sha256   TEXT NOT NULL CHECK (length(sha256) = 64),
  bytes    INTEGER NOT NULL CHECK (bytes >= 0)
) STRICT;
-- まだ済んでいない、消去の片付け。DBを詰め直してWALを空にする、索引のファイルを消す、直した写しを置く
CREATE TABLE unpacked(
  what TEXT PRIMARY KEY CHECK (what IN ('db', 'index', 'archive'))
) STRICT;

-- 控えの中だけに、1行ある。原本では空
CREATE TABLE backup(
  one     INTEGER PRIMARY KEY CHECK (one = 1),
  id      TEXT NOT NULL CHECK (length(id) = 26),
  op_id   TEXT NOT NULL CHECK (length(op_id) = 26),
  at      INTEGER NOT NULL CHECK (at >= 0),
  local   INTEGER NOT NULL,
  maker   TEXT NOT NULL CHECK (maker IN ('auto', 'automation', 'person', 'agent')),
  by_kind TEXT CHECK (by_kind IN ('wmh', 'name')),
  by_id   TEXT CHECK (length(by_id) = 26),
  objects INTEGER NOT NULL CHECK (objects >= 0),
  note_id TEXT CHECK (length(note_id) = 26),
  note_n  INTEGER CHECK (note_n >= 1),
  note_chain TEXT CHECK (length(note_chain) = 32),
  CHECK ((maker = 'auto') = (by_kind IS NULL)),
  CHECK ((by_kind IS NULL) = (by_id IS NULL)),
  CHECK ((note_id IS NULL) = (note_n IS NULL) AND (note_id IS NULL) = (note_chain IS NULL))
) STRICT;

-- ほかの場所へ書いたもの。書く前に残す。ファイルの名前は、どれも `name` から決まる。`done` は、
-- 書き終えて確かめたか。`at`、`generation`、`who` は、書いた操作の日時、そのときの世代、操作の照合値。
-- 控えから戻しても引き継ぐので、操作の行がないことがある
CREATE TABLE copies(
  op_id      TEXT PRIMARY KEY CHECK (length(op_id) = 26),
  kind       TEXT NOT NULL CHECK (kind IN ('backup', 'export')),
  place      TEXT NOT NULL CHECK (length(place) > 0),
  name       TEXT NOT NULL CHECK (length(name) > 0),
  done       INTEGER NOT NULL DEFAULT 0 CHECK (done IN (0, 1)),
  at         INTEGER NOT NULL CHECK (at >= 0),
  generation TEXT NOT NULL CHECK (length(generation) = 26),
  who        BLOB NOT NULL CHECK (length(who) = 32),
  -- 書き出したファイルの照合値。書き終えたときに決まる
  sha256     TEXT CHECK (length(sha256) = 64),
  CHECK ((kind = 'export' AND done = 1) = (sha256 IS NOT NULL))
) STRICT;

CREATE TABLE operations(
  op_id   TEXT PRIMARY KEY CHECK (length(op_id) = 26),
  name    TEXT NOT NULL,
  who     BLOB NOT NULL CHECK (length(who) = 32),
  input   BLOB CHECK (length(input) = 32),
  reply   TEXT NOT NULL CHECK (json_valid(reply)),
  by_kind TEXT CHECK (by_kind IN ('wmh', 'name', 'thread')),
  by_id   TEXT CHECK (length(by_id) = 26),
  channel TEXT CHECK (channel IN ('cli', 'screen')),
  -- 参照。文字のある所には、文章のIDを入れる
  source  TEXT CHECK (source NOT GLOB '*[^a-zA-Z0-9:/#=@._-]*'),
  at      INTEGER NOT NULL CHECK (at >= 0),
  by_name TEXT AS (CASE by_kind WHEN 'name' THEN by_id END)
          REFERENCES actors DEFERRABLE INITIALLY DEFERRED,
  CHECK ((by_kind IS NULL) = (by_id IS NULL))
) STRICT;

CREATE TABLE texts(
  id       TEXT PRIMARY KEY CHECK (length(id) = 26),
  obj      TEXT NOT NULL CHECK (obj GLOB 'actor/*' OR obj GLOB 'kbp:*' OR obj GLOB 'collection/*'
                                OR obj GLOB 'document/*'
                                OR (obj = 'operation/' || op_id AND field = 'reference')),
  field    TEXT NOT NULL CHECK ((field = 'name') = (obj GLOB 'actor/*')),
  body     TEXT NOT NULL,
  erasures INTEGER NOT NULL DEFAULT 0 CHECK (erasures >= 0),
  op_id    TEXT NOT NULL REFERENCES operations DEFERRABLE INITIALLY DEFERRED,
  -- 抜粋を原本と最後に照らして、残した日時。原本を尋ね始めた時。写したものでは、写した元のもの。まだ一度も照らせていなければ空
  matched  INTEGER CHECK (matched >= 0),
  actor    TEXT AS (CASE WHEN obj GLOB 'actor/*' THEN substr(obj, 7) END)
           REFERENCES actors DEFERRABLE INITIALLY DEFERRED,
  own      TEXT AS (CASE WHEN obj GLOB 'kbp:*' THEN obj END)
           REFERENCES scopes DEFERRABLE INITIALLY DEFERRED,
  collection TEXT AS (CASE WHEN obj GLOB 'collection/*' THEN substr(obj, 12) END)
           REFERENCES collections DEFERRABLE INITIALLY DEFERRED,
  document TEXT AS (CASE WHEN obj GLOB 'document/*' THEN substr(obj, 10) END)
           REFERENCES documents DEFERRABLE INITIALLY DEFERRED,
  UNIQUE (id, actor),
  UNIQUE (id, own),
  UNIQUE (id, collection),
  UNIQUE (id, document)
) STRICT;

CREATE TABLE actors(
  id        TEXT PRIMARY KEY CHECK (length(id) = 26),
  home      TEXT NOT NULL CHECK (home IN ('wmh', 'kbp')),
  kind      TEXT NOT NULL CHECK (kind IN ('person', 'agent', 'automation')),
  name_text TEXT UNIQUE,
  linked_to TEXT UNIQUE REFERENCES actors DEFERRABLE INITIALLY DEFERRED,
  -- WMHのActorの、最後に確かめた状態と日時。操作とは別に書き換わる
  standing   TEXT CHECK (standing IN ('active', 'retired', 'missing')),
  checked_at INTEGER CHECK (checked_at >= 0),
  op_id     TEXT NOT NULL REFERENCES operations DEFERRABLE INITIALLY DEFERRED,
  CHECK ((home = 'kbp') = (name_text IS NOT NULL)),
  CHECK ((home = 'wmh') = (standing IS NOT NULL) AND (home = 'wmh') = (checked_at IS NOT NULL)),
  FOREIGN KEY (name_text, id) REFERENCES texts(id, actor) DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TABLE events(
  seq    INTEGER PRIMARY KEY CHECK (seq >= 1),
  kind   TEXT NOT NULL,
  obj    TEXT NOT NULL
         CHECK (obj GLOB 'actor/*' OR obj GLOB 'kbp:*' OR obj GLOB 'operation/*'
                OR obj GLOB 'collection/*' OR (kind = 'redacted' AND obj GLOB 'document/*')),
  source TEXT CHECK (source NOT GLOB '*[^a-zA-Z0-9:/#=@._-]*'),
  op_id  TEXT NOT NULL REFERENCES operations DEFERRABLE INITIALLY DEFERRED,
  actor  TEXT AS (CASE WHEN obj GLOB 'actor/*' THEN substr(obj, 7) END)
         REFERENCES actors DEFERRABLE INITIALLY DEFERRED,
  -- 「消した」と公開範囲の変化は、控えから戻して失われた対象も指せる
  own    TEXT AS (CASE WHEN obj GLOB 'kbp:*' AND kind NOT IN ('redacted', 'visibility')
                         THEN obj END)
         REFERENCES scopes DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TABLE scopes(
  key            TEXT PRIMARY KEY,
  side           TEXT AS (CASE WHEN key GLOB 'kbp:*' THEN 'own' ELSE 'peer' END),
  ai             TEXT NOT NULL,
  external       TEXT NOT NULL CHECK (external IN ('none', 'limited', 'public')),
  their_ai       TEXT,
  their_external TEXT CHECK (their_external IN ('none', 'limited', 'public')),
  generation     TEXT CHECK (length(generation) = 26),
  reads          INTEGER CHECK (reads >= 1),
  checked_at     INTEGER CHECK (checked_at >= 0),
  -- 控えから戻した後、まだ読み直していないか
  restored       INTEGER NOT NULL DEFAULT 0 CHECK (restored IN (0, 1)),
  -- 1は、相手で変わったと読んだのに、まだ尋ね直していない。2は、値は読み直したが、控えから戻った後に、写した抜粋を原本と
  -- 照らせていない。3は、その両方。5は、3のうち、通常の消去通知で照らす版が限られるもの
  due            INTEGER NOT NULL DEFAULT 0 CHECK (due IN (0, 1, 2, 3, 5)),
  -- 相手が控えから戻る前に、公開範囲を変えたと分かり、まだ尋ね直していないか
  shut           INTEGER NOT NULL DEFAULT 0 CHECK (shut IN (0, 1)),
  -- 通常の変化で公開範囲が変わったと知り、まだ尋ね直していないか
  pending        INTEGER NOT NULL DEFAULT 0 CHECK (pending IN (0, 1)),
  -- 本文を消したと、一度でも読んだか
  erased         INTEGER NOT NULL DEFAULT 0 CHECK (erased IN (0, 1)),
  op_id          TEXT NOT NULL REFERENCES operations DEFERRABLE INITIALLY DEFERRED,
  text           TEXT AS (CASE WHEN key GLOB 'kbp:text/*' THEN substr(key, 10) END)
                 REFERENCES texts DEFERRABLE INITIALLY DEFERRED,
  CHECK (key NOT GLOB 'actor/*' AND key NOT GLOB 'operation/*' AND key NOT GLOB 'collection/*'),
  CHECK ((side = 'peer') = (their_ai IS NOT NULL)),
  CHECK ((side = 'peer') = (their_external IS NOT NULL)),
  CHECK ((key GLOB 'wmh:*' OR key GLOB 'acz:*') = (generation IS NOT NULL)),
  CHECK ((side = 'peer') = (reads IS NOT NULL)),
  CHECK (side = 'peer' OR (restored = 0 AND due = 0 AND erased = 0)),
  CHECK ((side = 'peer') = (checked_at IS NOT NULL))
) STRICT;

CREATE INDEX pending_scope ON scopes(key) WHERE pending OR shut;

CREATE TABLE basis(
  item   TEXT NOT NULL CHECK (item GLOB 'kbp:*')
         REFERENCES scopes DEFERRABLE INITIALLY DEFERRED,
  source TEXT NOT NULL REFERENCES scopes DEFERRABLE INITIALLY DEFERRED,
  op_id  TEXT NOT NULL REFERENCES operations DEFERRABLE INITIALLY DEFERRED,
  PRIMARY KEY (source, item)
) STRICT, WITHOUT ROWID;

CREATE TABLE entries(
  id    TEXT PRIMARY KEY CHECK (length(id) = 26),
  body  TEXT NOT NULL UNIQUE,
  rev   INTEGER NOT NULL DEFAULT 1 CHECK (rev >= 1),
  op_id TEXT NOT NULL REFERENCES operations DEFERRABLE INITIALLY DEFERRED,
  -- 最後に変えた操作
  changed TEXT NOT NULL REFERENCES operations DEFERRABLE INITIALLY DEFERRED,
  own   TEXT AS ('kbp:entry/' || id) REFERENCES scopes DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (body, own) REFERENCES texts(id, own) DEFERRABLE INITIALLY DEFERRED
) STRICT;

-- 投入を片付けた記録。足すだけで、今の状態は、行から決める。使ったものは、採用ごとに1行で、どの判断で使ったかを
-- 持つので、元に戻した採用の行は、数えない。`reason` は、別の値を持つ文章
CREATE TABLE entry_results(
  entry    TEXT NOT NULL REFERENCES entries DEFERRABLE INITIALLY DEFERRED,
  n        INTEGER NOT NULL CHECK (n >= 1),
  act      TEXT NOT NULL CHECK (act IN ('used', 'dropped')),
  decision TEXT REFERENCES decisions DEFERRABLE INITIALLY DEFERRED,
  reason   TEXT,
  op_id    TEXT NOT NULL REFERENCES operations DEFERRABLE INITIALLY DEFERRED,
  reason_own TEXT AS ('kbp:text/' || reason),
  PRIMARY KEY (entry, n),
  CHECK ((act = 'used') = (decision IS NOT NULL)),
  CHECK ((act = 'dropped') = (reason IS NOT NULL)),
  FOREIGN KEY (reason, reason_own) REFERENCES texts(id, own) DEFERRABLE INITIALLY DEFERRED
) STRICT, WITHOUT ROWID;

-- 知識の、版によらない所。第1版と一緒に作る
CREATE TABLE knowledge(
  id    TEXT PRIMARY KEY CHECK (length(id) = 26),
  state TEXT NOT NULL CHECK (state IN ('current', 'superseded', 'retired')),
  replaced_by TEXT REFERENCES knowledge DEFERRABLE INITIALLY DEFERRED,
  rev   INTEGER NOT NULL CHECK (rev >= 1),
  -- 人が認めた公開範囲。すべて不可から始め、作る操作の終わりに、今の版の値まで広げる。今の版の値より厳しくはしない。返事にも変化にも
  -- 出ないので、これだけが変わっても、更新番号は上げない
  agreed TEXT NOT NULL DEFAULT '{\"ai\":{\"all\":\"deny\",\"except\":{}},\"external\":\"none\"}',
  -- 最後に変えた操作。その対象を送れる相手なら、いつも見せる操作のうち、最後のものと、そのときの更新番号。
  -- 作った操作
  changed TEXT NOT NULL REFERENCES operations DEFERRABLE INITIALLY DEFERRED,
  shown TEXT NOT NULL REFERENCES operations DEFERRABLE INITIALLY DEFERRED,
  shown_rev INTEGER NOT NULL CHECK (shown_rev BETWEEN 1 AND rev),
  op_id TEXT NOT NULL REFERENCES operations DEFERRABLE INITIALLY DEFERRED,
  first INTEGER AS (1),
  CHECK (replaced_by <> id),
  CHECK (state <> 'current' OR replaced_by IS NULL),
  CHECK (state <> 'superseded' OR replaced_by IS NOT NULL),
  FOREIGN KEY (id, first) REFERENCES knowledge_versions(id, version)
    DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TABLE knowledge_versions(
  id        TEXT NOT NULL REFERENCES knowledge DEFERRABLE INITIALLY DEFERRED,
  version   INTEGER NOT NULL CHECK (version >= 1),
  kind      TEXT NOT NULL CHECK (kind IN ('finding', 'method')),
  title     TEXT NOT NULL,
  summary   TEXT NOT NULL,
  applies_when TEXT,
  not_when  TEXT,
  env_note  TEXT,
  checked_scope TEXT NOT NULL,
  body      TEXT NOT NULL,
  support   TEXT NOT NULL CHECK (support IN ('hypothesis', 'confirmed', 'refuted')),
  impact    TEXT NOT NULL CHECK (impact IN ('high', 'normal')),
  -- 案を書いた人。操作した人は、採用した人
  author_kind TEXT NOT NULL CHECK (author_kind IN ('wmh', 'name')),
  author_id TEXT NOT NULL CHECK (length(author_id) = 26),
  op_id     TEXT NOT NULL REFERENCES operations DEFERRABLE INITIALLY DEFERRED,
  author_name TEXT AS (CASE author_kind WHEN 'name' THEN author_id END)
            REFERENCES actors DEFERRABLE INITIALLY DEFERRED,
  own       TEXT AS ('kbp:knowledge/' || id || '@' || version)
            REFERENCES scopes DEFERRABLE INITIALLY DEFERRED,
  PRIMARY KEY (id, version),
  FOREIGN KEY (title, own) REFERENCES texts(id, own) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (summary, own) REFERENCES texts(id, own) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (applies_when, own) REFERENCES texts(id, own) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (not_when, own) REFERENCES texts(id, own) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (env_note, own) REFERENCES texts(id, own) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (checked_scope, own) REFERENCES texts(id, own) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (body, own) REFERENCES texts(id, own) DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TABLE version_works(
  id      TEXT NOT NULL,
  version INTEGER NOT NULL,
  n       INTEGER NOT NULL CHECK (n >= 1),
  work    TEXT NOT NULL CHECK (length(work) > 0 AND work NOT GLOB '*[^a-z]*'),
  PRIMARY KEY (id, version, n),
  UNIQUE (id, version, work),
  FOREIGN KEY (id, version) REFERENCES knowledge_versions DEFERRABLE INITIALLY DEFERRED
) STRICT, WITHOUT ROWID;

CREATE TABLE version_words(
  id      TEXT NOT NULL,
  version INTEGER NOT NULL,
  kind    TEXT NOT NULL CHECK (kind IN ('topic', 'cue')),
  n       INTEGER NOT NULL CHECK (n >= 1),
  word    TEXT NOT NULL,
  own     TEXT AS ('kbp:knowledge/' || id || '@' || version),
  PRIMARY KEY (id, version, kind, n),
  FOREIGN KEY (id, version) REFERENCES knowledge_versions DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (word, own) REFERENCES texts(id, own) DEFERRABLE INITIALLY DEFERRED
) STRICT, WITHOUT ROWID;

CREATE TABLE version_exceptions(
  id      TEXT NOT NULL,
  version INTEGER NOT NULL,
  n       INTEGER NOT NULL CHECK (n >= 1),
  body    TEXT NOT NULL,
  own     TEXT AS ('kbp:knowledge/' || id || '@' || version),
  PRIMARY KEY (id, version, n),
  FOREIGN KEY (id, version) REFERENCES knowledge_versions DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (body, own) REFERENCES texts(id, own) DEFERRABLE INITIALLY DEFERRED
) STRICT, WITHOUT ROWID;

-- 知識どうしの関係。`removed` は、外した操作
CREATE TABLE relations(
  id        TEXT PRIMARY KEY CHECK (length(id) = 26),
  knowledge TEXT NOT NULL REFERENCES knowledge DEFERRABLE INITIALLY DEFERRED,
  kind      TEXT NOT NULL
            CHECK (kind IN ('premise', 'general', 'exception', 'conflict', 'supersedes')),
  other     TEXT NOT NULL CHECK (other <> knowledge),
  version   INTEGER NOT NULL,
  op_id     TEXT NOT NULL REFERENCES operations DEFERRABLE INITIALLY DEFERRED,
  removed   TEXT REFERENCES operations DEFERRABLE INITIALLY DEFERRED,
  -- 取り消しで足し直したなら、外した元の関係
  copied_from TEXT REFERENCES relations DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (other, version) REFERENCES knowledge_versions DEFERRABLE INITIALLY DEFERRED
) STRICT;
CREATE UNIQUE INDEX relations_once ON relations(knowledge, kind, other) WHERE removed IS NULL;

-- 根拠。抜粋、補足、取り消した理由は、別の値を持つ文章。`cancelled` は、取り消した操作
CREATE TABLE evidence(
  id        TEXT PRIMARY KEY CHECK (length(id) = 26),
  knowledge TEXT NOT NULL REFERENCES knowledge DEFERRABLE INITIALLY DEFERRED,
  ref       TEXT NOT NULL CHECK (ref NOT GLOB '*[^a-zA-Z0-9:/#=@._-]*'),
  role      TEXT NOT NULL CHECK (role IN ('origin', 'support', 'counter', 'case', 'applied')),
  depth     TEXT NOT NULL CHECK (depth IN ('checked', 'secondary', 'summary', 'unchecked')),
  excerpt   TEXT UNIQUE,
  note      TEXT UNIQUE,
  op_id     TEXT NOT NULL REFERENCES operations DEFERRABLE INITIALLY DEFERRED,
  cancelled TEXT REFERENCES operations DEFERRABLE INITIALLY DEFERRED,
  reason    TEXT UNIQUE,
  -- 統合か取り消しで写したなら、写した元の根拠
  copied_from TEXT REFERENCES evidence DEFERRABLE INITIALLY DEFERRED,
  -- 指す先。`touches` の `cause` と同じ書き方で、`ref` の中の文字を消しても、日時と印を見せてよい相手が決まる
  cause     TEXT NOT NULL CHECK (length(cause) > 0 AND cause NOT GLOB '*[^a-zA-Z0-9:/#=@ -]*'),
  target    TEXT AS (CASE WHEN ref GLOB 'git:*' THEN substr(ref, 1, instr(ref, '@') - 1)
                       WHEN instr(ref, '/') > 0 THEN substr(ref, 1, instr(ref, '/') + 26)
                       ELSE '' END),
  excerpt_own TEXT AS ('kbp:text/' || excerpt),
  note_own  TEXT AS ('kbp:text/' || note),
  reason_own TEXT AS ('kbp:text/' || reason),
  CHECK ((cancelled IS NULL) = (reason IS NULL)),
  FOREIGN KEY (excerpt, excerpt_own) REFERENCES texts(id, own) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (note, note_own) REFERENCES texts(id, own) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (reason, reason_own) REFERENCES texts(id, own) DEFERRABLE INITIALLY DEFERRED
) STRICT;
CREATE INDEX evidence_knowledge ON evidence(knowledge);
CREATE INDEX evidence_target ON evidence(target);
CREATE INDEX evidence_copied ON evidence(copied_from) WHERE copied_from IS NOT NULL;

-- 変更案の、版によらない所。第1版と一緒に作る。種類と対象の知識は変えられない
CREATE TABLE proposals(
  id      TEXT PRIMARY KEY CHECK (length(id) = 26),
  action  TEXT NOT NULL CHECK (action IN ('new', 'revise', 'link', 'retire', 'scope', 'words')),
  target  TEXT REFERENCES knowledge DEFERRABLE INITIALLY DEFERRED,
  state   TEXT NOT NULL
          CHECK (state IN ('open', 'returned', 'accepted', 'rejected', 'withdrawn')),
  -- KBPが作った、「元に戻す」ものか
  restores INTEGER NOT NULL DEFAULT 0 CHECK (restores IN (0, 1)),
  rev     INTEGER NOT NULL CHECK (rev >= 1),
  -- 最後に変えた操作。その対象を送れる相手なら、いつも見せる操作のうち、最後のものと、そのときの更新番号。
  -- 作った操作
  changed TEXT NOT NULL REFERENCES operations DEFERRABLE INITIALLY DEFERRED,
  shown TEXT NOT NULL REFERENCES operations DEFERRABLE INITIALLY DEFERRED,
  shown_rev INTEGER NOT NULL CHECK (shown_rev BETWEEN 1 AND rev),
  op_id   TEXT NOT NULL REFERENCES operations DEFERRABLE INITIALLY DEFERRED,
  first   INTEGER AS (1),
  CHECK ((action IN ('new', 'words')) = (target IS NULL)),
  CHECK (restores = 0 OR (action = 'scope' AND state <> 'returned')),
  FOREIGN KEY (id, first) REFERENCES proposal_versions(id, version)
    DEFERRABLE INITIALLY DEFERRED
) STRICT;

-- 「元に戻す」変更案は、知識ごとに一つだけが、確認待ちになる
CREATE UNIQUE INDEX proposals_restoring ON proposals(target) WHERE restores = 1 AND state = 'open';

CREATE TABLE proposal_versions(
  id        TEXT NOT NULL REFERENCES proposals DEFERRABLE INITIALLY DEFERRED,
  version   INTEGER NOT NULL CHECK (version >= 1),
  -- 対象の知識と、見ていた版。置き換え先と、見ていた版
  target    TEXT,
  base      INTEGER,
  next      TEXT,
  next_version INTEGER,
  -- 公開範囲を緩める変更案の、書いたときの対象の値と、緩めた後の値
  was       TEXT,
  wanted    TEXT,
  kind      TEXT CHECK (kind IN ('finding', 'method')),
  support   TEXT CHECK (support IN ('hypothesis', 'confirmed', 'refuted')),
  impact    TEXT CHECK (impact IN ('high', 'normal')),
  -- 作業の種類を、空白で区切る
  works     TEXT NOT NULL CHECK (works NOT GLOB '*[^a-z ]*'),
  -- 本文の元のうち、書き手が挙げた件数。後ろの残りは、対象と置き換える知識
  cited     INTEGER NOT NULL CHECK (cited >= 0),
  author_kind TEXT NOT NULL CHECK (author_kind IN ('wmh', 'name')),
  author_id TEXT NOT NULL CHECK (length(author_id) = 26),
  op_id     TEXT NOT NULL REFERENCES operations DEFERRABLE INITIALLY DEFERRED,
  author_name TEXT AS (CASE author_kind WHEN 'name' THEN author_id END)
            REFERENCES actors DEFERRABLE INITIALLY DEFERRED,
  own       TEXT AS ('kbp:proposal/' || id || '@' || version)
            REFERENCES scopes DEFERRABLE INITIALLY DEFERRED,
  PRIMARY KEY (id, version),
  CHECK ((was IS NULL) = (wanted IS NULL)),
  CHECK ((target IS NULL) = (base IS NULL) AND (next IS NULL) = (next_version IS NULL)),
  FOREIGN KEY (target, base) REFERENCES knowledge_versions DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (next, next_version) REFERENCES knowledge_versions DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TABLE proposal_texts(
  id      TEXT NOT NULL,
  version INTEGER NOT NULL,
  field   TEXT NOT NULL,
  n       INTEGER NOT NULL CHECK (n >= 1),
  body    TEXT NOT NULL,
  -- 足す語と外す語の、結ぶ先：対象の語の番号か、作業の種類
  topic   INTEGER,
  work    TEXT CHECK (length(work) > 0 AND work NOT GLOB '*[^a-z]*'),
  own     TEXT AS ('kbp:proposal/' || id || '@' || version),
  topic_field TEXT AS (CASE WHEN topic IS NOT NULL THEN 'topic' END),
  PRIMARY KEY (id, version, field, n),
  CHECK ((field IN ('synonym', 'cut')) = ((topic IS NULL) <> (work IS NULL))),
  FOREIGN KEY (id, version, topic_field, topic) REFERENCES proposal_texts
    DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (id, version) REFERENCES proposal_versions DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (body, own) REFERENCES texts(id, own) DEFERRABLE INITIALLY DEFERRED
) STRICT, WITHOUT ROWID;

-- 足す根拠と、取り消す根拠。抜粋、補足、取り消す理由は、別の値を持つ文章で、採用すると、根拠が引き継ぐ
CREATE TABLE proposal_evidence(
  id        TEXT NOT NULL,
  version   INTEGER NOT NULL,
  act       TEXT NOT NULL CHECK (act IN ('add', 'cancel')),
  n         INTEGER NOT NULL CHECK (n >= 1),
  -- 足す根拠のIDか、取り消す根拠
  evidence  TEXT NOT NULL CHECK (length(evidence) = 26),
  ref       TEXT CHECK (ref NOT GLOB '*[^a-zA-Z0-9:/#=@._-]*'),
  role      TEXT CHECK (role IN ('origin', 'support', 'counter', 'case', 'applied')),
  depth     TEXT CHECK (depth IN ('checked', 'secondary', 'summary', 'unchecked')),
  excerpt   TEXT,
  note      TEXT,
  reason    TEXT,
  -- 足す根拠か、取り消す根拠の指す先。`evidence` と同じ
  cause     TEXT NOT NULL CHECK (length(cause) > 0 AND cause NOT GLOB '*[^a-zA-Z0-9:/#=@ -]*'),
  target    TEXT AS (CASE WHEN ref GLOB 'git:*' THEN substr(ref, 1, instr(ref, '@') - 1)
                       WHEN instr(ref, '/') > 0 THEN substr(ref, 1, instr(ref, '/') + 26)
                       ELSE '' END),
  cancelled TEXT AS (CASE act WHEN 'cancel' THEN evidence END)
            REFERENCES evidence DEFERRABLE INITIALLY DEFERRED,
  excerpt_own TEXT AS ('kbp:text/' || excerpt),
  note_own  TEXT AS ('kbp:text/' || note),
  reason_own TEXT AS ('kbp:text/' || reason),
  PRIMARY KEY (id, version, act, n),
  CHECK ((act = 'add') = (ref IS NOT NULL AND role IS NOT NULL AND depth IS NOT NULL)),
  CHECK ((act = 'cancel') = (reason IS NOT NULL)),
  FOREIGN KEY (id, version) REFERENCES proposal_versions DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (excerpt, excerpt_own) REFERENCES texts(id, own) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (note, note_own) REFERENCES texts(id, own) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (reason, reason_own) REFERENCES texts(id, own) DEFERRABLE INITIALLY DEFERRED
) STRICT, WITHOUT ROWID;
CREATE INDEX proposal_evidence_target ON proposal_evidence(target);

-- 足す関係、外す関係、置き換える知識、外す照合例
CREATE TABLE proposal_relations(
  id        TEXT NOT NULL,
  version   INTEGER NOT NULL,
  act       TEXT NOT NULL CHECK (act IN ('add', 'remove', 'replace', 'forget')),
  n         INTEGER NOT NULL CHECK (n >= 1),
  kind      TEXT CHECK (kind IN ('premise', 'general', 'exception', 'conflict')),
  other     TEXT,
  other_version INTEGER,
  relation  TEXT REFERENCES relations DEFERRABLE INITIALLY DEFERRED,
  example   TEXT REFERENCES examples DEFERRABLE INITIALLY DEFERRED,
  PRIMARY KEY (id, version, act, n),
  CHECK ((act = 'add') = (kind IS NOT NULL)),
  CHECK ((act = 'remove') = (relation IS NOT NULL)),
  CHECK ((act = 'forget') = (example IS NOT NULL)),
  CHECK ((act IN ('remove', 'forget')) = (other IS NULL) AND (other IS NULL) = (other_version IS NULL)),
  FOREIGN KEY (id, version) REFERENCES proposal_versions DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (other, other_version) REFERENCES knowledge_versions DEFERRABLE INITIALLY DEFERRED
) STRICT, WITHOUT ROWID;

-- 変更案の判断。`decided_id` があれば、その人の判断を、操作したエージェントが代わりに記録したもの。なければ、判断した
-- 人は、操作した人
CREATE TABLE decisions(
  id       TEXT PRIMARY KEY CHECK (length(id) = 26),
  proposal TEXT NOT NULL,
  version  INTEGER NOT NULL,
  result   TEXT NOT NULL CHECK (result IN ('accepted', 'returned', 'rejected', 'withdrawn')),
  -- 操作した人が、この変更案の版を一つでも書いたか
  by_author INTEGER NOT NULL CHECK (by_author IN (0, 1)),
  decided_kind TEXT CHECK (decided_kind IN ('wmh', 'name')),
  decided_id TEXT REFERENCES actors DEFERRABLE INITIALLY DEFERRED,
  -- 採用だけにある：要った判断、人が決める訳、変えた知識（`words` にはない）、作った版、採用の前の版
  needed   TEXT CHECK (needed IN ('author', 'other', 'person')),
  why      TEXT CHECK (why IN ('high_impact', 'conflict', 'loosen', 'hidden_high_impact')),
  knowledge TEXT REFERENCES knowledge DEFERRABLE INITIALLY DEFERRED,
  made     INTEGER,
  before   INTEGER,
  -- 別の値を持つ文章
  reason   TEXT,
  op_id    TEXT NOT NULL REFERENCES operations DEFERRABLE INITIALLY DEFERRED,
  reason_own TEXT AS ('kbp:text/' || reason),
  CHECK ((decided_kind IS NULL) = (decided_id IS NULL)
         AND (decided_id IS NULL OR result <> 'withdrawn')),
  CHECK ((result = 'accepted') = (needed IS NOT NULL)),
  CHECK ((needed IS NOT NULL OR knowledge IS NULL) AND (needed IS 'person') = (why IS NOT NULL)),
  CHECK ((knowledge IS NULL) = (made IS NULL AND before IS NULL)),
  FOREIGN KEY (knowledge, made) REFERENCES knowledge_versions DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (knowledge, before) REFERENCES knowledge_versions DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (proposal, version) REFERENCES proposal_versions DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (reason, reason_own) REFERENCES texts(id, own) DEFERRABLE INITIALLY DEFERRED
) STRICT;

-- 代理の記録を、本人が確かめた結果。`restored` は、元に戻したか。`made` は、前の版の中身で作った、同じ知識の版。`reason` は、
-- 別の値を持つ文章
CREATE TABLE decision_reviews(
  decision TEXT PRIMARY KEY REFERENCES decisions DEFERRABLE INITIALLY DEFERRED,
  act      TEXT NOT NULL CHECK (act IN ('confirm', 'cancel')),
  restored INTEGER NOT NULL CHECK (restored IN (0, 1)),
  made     INTEGER,
  reason   TEXT,
  op_id    TEXT NOT NULL REFERENCES operations DEFERRABLE INITIALLY DEFERRED,
  reason_own TEXT AS ('kbp:text/' || reason),
  CHECK (act = 'cancel' OR restored = 0),
  CHECK (act = 'confirm' OR reason IS NOT NULL),
  CHECK (restored = 1 OR made IS NULL),
  FOREIGN KEY (reason, reason_own) REFERENCES texts(id, own) DEFERRABLE INITIALLY DEFERRED
) STRICT;
CREATE TRIGGER decision_reviews_proxy BEFORE INSERT ON decision_reviews
WHEN NOT EXISTS (SELECT 1 FROM decisions WHERE id = NEW.decision AND decided_id IS NOT NULL)
BEGIN SELECT RAISE(ABORT, '代理の記録ではない'); END;

-- 採用で、影響か矛盾のために人が決めることになった、訳のすべて。`cause` は `touches` と同じで、送れる訳だけを見せる
CREATE TABLE decision_causes(
  decision TEXT NOT NULL REFERENCES decisions DEFERRABLE INITIALLY DEFERRED,
  n     INTEGER NOT NULL CHECK (n >= 1),
  why   TEXT NOT NULL CHECK (why IN ('high_impact', 'conflict')),
  cause TEXT NOT NULL CHECK (cause NOT GLOB '*[^a-zA-Z0-9:/#=@ -]*'),
  PRIMARY KEY (decision, n)
) STRICT, WITHOUT ROWID;

-- 知識と変更案の更新番号を上げた操作のうち、送れない相手には日時を見せないものの、きっかけ。一つの操作に二つ以上あれば、どれかを
-- 送れる相手に見せる。いつも見せる操作は、ここには入れず、対象の行の `shown` に持つ。
--
-- `cause` は、すべてを送れるときだけ見せる、対象と版の参照を、空白で並べたもの。`document/<ID>` は、Gitの文書。文章は入れない
CREATE TABLE touches(
  obj   TEXT NOT NULL CHECK (obj GLOB 'kbp:knowledge/*' OR obj GLOB 'kbp:proposal/*'),
  rev   INTEGER NOT NULL CHECK (rev >= 2),
  cause TEXT NOT NULL CHECK (length(cause) > 0 AND cause NOT GLOB '*[^a-zA-Z0-9:/#=@ -]*'),
  op_id TEXT NOT NULL REFERENCES operations DEFERRABLE INITIALLY DEFERRED,
  PRIMARY KEY (obj, rev, cause)
) STRICT, WITHOUT ROWID;

-- 見直しの印。きっかけごとに1行とし、一緒に付けた行を `mark`（初めの行の番号）でまとめて、一つの印として見せる。`cause` は
-- `touches` と同じで、空ならいつも見せる。`cleared` は、消した操作。理由は、どちらも別の値を持つ文章
CREATE TABLE review_marks(
  knowledge TEXT NOT NULL REFERENCES knowledge DEFERRABLE INITIALLY DEFERRED,
  n        INTEGER NOT NULL CHECK (n >= 1),
  kind     TEXT NOT NULL CHECK (kind IN ('scope', 'counter', 'conflict', 'source_changed',
                                         'source_lost', 'example', 'manual')),
  mark     INTEGER NOT NULL CHECK (mark BETWEEN 1 AND n),
  cause    TEXT NOT NULL CHECK (cause NOT GLOB '*[^a-zA-Z0-9:/#=@ -]*'),
  reason   TEXT,
  op_id    TEXT NOT NULL REFERENCES operations DEFERRABLE INITIALLY DEFERRED,
  cleared  TEXT REFERENCES operations DEFERRABLE INITIALLY DEFERRED,
  cleared_reason TEXT,
  reason_own TEXT AS ('kbp:text/' || reason),
  cleared_own TEXT AS ('kbp:text/' || cleared_reason),
  PRIMARY KEY (knowledge, n),
  CHECK (kind <> 'manual' OR reason IS NOT NULL),
  CHECK ((cleared IS NULL) = (cleared_reason IS NULL)),
  FOREIGN KEY (reason, reason_own) REFERENCES texts(id, own) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (cleared_reason, cleared_own) REFERENCES texts(id, own) DEFERRABLE INITIALLY DEFERRED
) STRICT, WITHOUT ROWID;
CREATE UNIQUE INDEX review_marks_once ON review_marks(knowledge, kind, cause)
  WHERE cleared IS NULL;
CREATE TRIGGER review_marks_cleared BEFORE UPDATE ON review_marks
WHEN OLD.cleared IS NOT NULL OR NEW.cleared IS NULL
  OR (NEW.knowledge, NEW.n, NEW.kind, NEW.op_id) <> (OLD.knowledge, OLD.n, OLD.kind, OLD.op_id)
  OR (NEW.mark, NEW.cause) <> (OLD.mark, OLD.cause) OR NEW.reason IS NOT OLD.reason
BEGIN SELECT RAISE(ABORT, '一度だけ、消せる'); END;

-- 作業の種類ごとの、文から拾う語の、初めの分。製品が持つ決まったものなので、`texts` に置かず、値も持たない。`removed` は、
-- 外した操作。外した採用が取り消されれば、空に戻す
CREATE TABLE work_words(
  work TEXT NOT NULL CHECK (length(work) > 0 AND work NOT GLOB '*[^a-z]*'),
  n    INTEGER NOT NULL CHECK (n >= 1),
  word TEXT NOT NULL CHECK (length(word) > 0),
  removed TEXT REFERENCES operations DEFERRABLE INITIALLY DEFERRED,
  PRIMARY KEY (work, n)
) STRICT, WITHOUT ROWID;
CREATE TRIGGER work_words_removed BEFORE UPDATE ON work_words
WHEN (NEW.removed IS NULL) = (OLD.removed IS NULL)
  OR (NEW.work, NEW.n, NEW.word) <> (OLD.work, OLD.n, OLD.word)
BEGIN SELECT RAISE(ABORT, '外すか戻すことだけができる'); END;

-- 変更案で足した、対象の語の同義語と、作業の種類を拾う語。語も、結ぶ先も、採用した変更案の版の文章を指すだけなので、値は、その
-- 版の値になる。採用ごとに行を足す。`removed` は、外した操作。外した採用が取り消されれば、空に戻す
CREATE TABLE topic_words(
  proposal TEXT NOT NULL,
  version  INTEGER NOT NULL,
  n        INTEGER NOT NULL,
  op_id    TEXT NOT NULL REFERENCES operations DEFERRABLE INITIALLY DEFERRED,
  removed  TEXT REFERENCES operations DEFERRABLE INITIALLY DEFERRED,
  field    TEXT AS ('synonym'),
  PRIMARY KEY (proposal, version, n),
  FOREIGN KEY (proposal, version, field, n) REFERENCES proposal_texts
    DEFERRABLE INITIALLY DEFERRED
) STRICT, WITHOUT ROWID;
CREATE TRIGGER topic_words_removed BEFORE UPDATE ON topic_words
WHEN (NEW.removed IS NULL) = (OLD.removed IS NULL)
  OR (NEW.proposal, NEW.version, NEW.n, NEW.op_id)
     <> (OLD.proposal, OLD.version, OLD.n, OLD.op_id)
BEGIN SELECT RAISE(ABORT, '外すか戻すことだけができる'); END;

-- 知識に付いた照合例。`id` は、採用した変更案の版の `show` か `hide` の文章で、値も、その版の値になる。`removed` は、外した
-- 操作。外した採用が取り消されれば、空に戻す。だれがいつ外したかは、`decisions` に残る
CREATE TABLE examples(
  id        TEXT PRIMARY KEY REFERENCES texts DEFERRABLE INITIALLY DEFERRED,
  knowledge TEXT NOT NULL REFERENCES knowledge DEFERRABLE INITIALLY DEFERRED,
  op_id     TEXT NOT NULL REFERENCES operations DEFERRABLE INITIALLY DEFERRED,
  removed   TEXT REFERENCES operations DEFERRABLE INITIALLY DEFERRED
) STRICT;
CREATE INDEX examples_knowledge ON examples(knowledge);
CREATE TRIGGER examples_text BEFORE INSERT ON examples
WHEN NOT EXISTS (SELECT 1 FROM texts WHERE id = NEW.id AND field IN ('show', 'hide')
                                       AND obj GLOB 'kbp:proposal/*')
BEGIN SELECT RAISE(ABORT, '変更案の照合例ではない'); END;
CREATE TRIGGER examples_fixed BEFORE UPDATE ON examples
WHEN (NEW.id, NEW.knowledge, NEW.op_id) <> (OLD.id, OLD.knowledge, OLD.op_id)
  OR (NEW.removed IS NULL) = (OLD.removed IS NULL)
BEGIN SELECT RAISE(ABORT, '外すか戻すことだけができる'); END;

-- 資料の、版ごとの行。種類も含めて、版によらない項目はない。版の一部になる表（目次とファイル）を先に、この行を
-- 最後に書く。この行があれば、もう足せない
CREATE TABLE source_versions(
  id        TEXT NOT NULL CHECK (length(id) = 26),
  version   INTEGER NOT NULL CHECK (version >= 1),
  class     TEXT NOT NULL
            CHECK (class IN ('tool', 'skill', 'paper', 'video', 'audio', 'image', 'file',
                             'archive')),
  title     TEXT NOT NULL,
  summary   TEXT NOT NULL,
  place     TEXT NOT NULL,
  caution   TEXT,
  terms     TEXT,
  version_check TEXT,
  self_made INTEGER NOT NULL CHECK (self_made IN (0, 1)),
  op_id     TEXT NOT NULL REFERENCES operations DEFERRABLE INITIALLY DEFERRED,
  -- 写しだけが持つ、旧い参照と記録の数。写しの版は1だけ
  old       TEXT,
  records   INTEGER CHECK (records >= 0),
  own       TEXT AS ('kbp:source/' || id || '@' || version)
            REFERENCES scopes DEFERRABLE INITIALLY DEFERRED,
  CHECK ((class = 'archive') = (old IS NOT NULL)),
  CHECK ((old IS NULL) = (records IS NULL)),
  CHECK (class <> 'archive' OR version = 1),
  PRIMARY KEY (id, version),
  FOREIGN KEY (old, own) REFERENCES texts(id, own) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (title, own) REFERENCES texts(id, own) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (summary, own) REFERENCES texts(id, own) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (place, own) REFERENCES texts(id, own) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (caution, own) REFERENCES texts(id, own) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (terms, own) REFERENCES texts(id, own) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (version_check, own) REFERENCES texts(id, own) DEFERRABLE INITIALLY DEFERRED
) STRICT;

CREATE TABLE source_toc(
  id      TEXT NOT NULL,
  version INTEGER NOT NULL,
  n       INTEGER NOT NULL CHECK (n >= 1),
  heading TEXT NOT NULL,
  place   TEXT NOT NULL,
  own     TEXT AS ('kbp:source/' || id || '@' || version),
  PRIMARY KEY (id, version, n),
  FOREIGN KEY (id, version) REFERENCES source_versions DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (heading, own) REFERENCES texts(id, own) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (place, own) REFERENCES texts(id, own) DEFERRABLE INITIALLY DEFERRED
) STRICT, WITHOUT ROWID;

CREATE TABLE source_files(
  id      TEXT NOT NULL,
  version INTEGER NOT NULL,
  n       INTEGER NOT NULL CHECK (n >= 1),
  name    TEXT NOT NULL,
  sha256  TEXT NOT NULL CHECK (length(sha256) = 64 AND sha256 NOT GLOB '*[^0-9a-f]*'),
  bytes   INTEGER NOT NULL CHECK (bytes >= 0),
  -- 写しの本文を、何回消したか。消すと、照合値と大きさも変わる
  erasures INTEGER NOT NULL DEFAULT 0 CHECK (erasures >= 0),
  own     TEXT AS ('kbp:source/' || id || '@' || version),
  PRIMARY KEY (id, version, n),
  FOREIGN KEY (id, version) REFERENCES source_versions DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (name, own) REFERENCES texts(id, own) DEFERRABLE INITIALLY DEFERRED
) STRICT, WITHOUT ROWID;
CREATE INDEX source_files_sha256 ON source_files(sha256);

-- 対象が使った参照を、書かれた順に。`target` は、版と箇所とGitのパスを除いた部分で、逆引きに使う
CREATE TABLE refs(
  obj    TEXT NOT NULL REFERENCES scopes DEFERRABLE INITIALLY DEFERRED,
  role   TEXT NOT NULL CHECK (role IN ('basis', 'source', 'cited')),
  n      INTEGER NOT NULL CHECK (n >= 1),
  ref    TEXT NOT NULL CHECK (ref NOT GLOB '*[^a-zA-Z0-9:/#=@._-]*'),
  op_id  TEXT NOT NULL REFERENCES operations DEFERRABLE INITIALLY DEFERRED,
  target TEXT AS (CASE WHEN ref GLOB 'git:*' THEN substr(ref, 1, instr(ref, '@') - 1)
                       WHEN instr(ref, '/') > 0 THEN substr(ref, 1, instr(ref, '/') + 26)
                       ELSE '' END),
  PRIMARY KEY (obj, role, n)
) STRICT, WITHOUT ROWID;
CREATE INDEX refs_target ON refs(target);

CREATE TABLE scope_changes(
  op_id        TEXT NOT NULL REFERENCES operations DEFERRABLE INITIALLY DEFERRED,
  key          TEXT NOT NULL REFERENCES scopes DEFERRABLE INITIALLY DEFERRED,
  before       TEXT NOT NULL,
  after        TEXT NOT NULL,
  their_before TEXT,
  their_after  TEXT,
  cause        TEXT NOT NULL CHECK (cause IN
               ('reread', 'resync', 'tighten', 'derived', 'restore', 'loosen')),
  root         TEXT REFERENCES scopes DEFERRABLE INITIALLY DEFERRED,
  reason       TEXT REFERENCES texts DEFERRABLE INITIALLY DEFERRED,
  PRIMARY KEY (op_id, key)
) STRICT, WITHOUT ROWID;

CREATE TRIGGER basis_late BEFORE INSERT ON basis
WHEN EXISTS (SELECT 1 FROM scopes WHERE key = NEW.item)
BEGIN SELECT RAISE(ABORT, '元は、作るときにだけ決められる'); END;
CREATE TRIGGER refs_late BEFORE INSERT ON refs
WHEN EXISTS (SELECT 1 FROM scopes WHERE key = NEW.obj)
BEGIN SELECT RAISE(ABORT, '使った参照は、作るときにだけ決められる'); END;
CREATE TRIGGER knowledge_fixed BEFORE UPDATE OF id, op_id ON knowledge
BEGIN SELECT RAISE(ABORT, '書き換えられない列'); END;
CREATE TRIGGER proposals_fixed BEFORE UPDATE OF id, action, target, restores, op_id ON proposals
BEGIN SELECT RAISE(ABORT, '書き換えられない列'); END;
CREATE TRIGGER proposal_versions_target BEFORE INSERT ON proposal_versions
WHEN NEW.target IS NOT (SELECT target FROM proposals WHERE id = NEW.id)
BEGIN SELECT RAISE(ABORT, '変更案と違う対象の版は書けない'); END;
CREATE TRIGGER knowledge_shown BEFORE UPDATE OF shown, shown_rev ON knowledge
WHEN (NEW.shown, NEW.shown_rev) <> (NEW.changed, NEW.rev) OR NEW.shown_rev <= OLD.shown_rev
BEGIN SELECT RAISE(ABORT, 'いつも見せるのは、最後に変えた操作だけ'); END;
CREATE TRIGGER proposals_shown BEFORE UPDATE OF shown, shown_rev ON proposals
WHEN (NEW.shown, NEW.shown_rev) <> (NEW.changed, NEW.rev) OR NEW.shown_rev <= OLD.shown_rev
BEGIN SELECT RAISE(ABORT, 'いつも見せるのは、最後に変えた操作だけ'); END;
CREATE TRIGGER touches_now BEFORE INSERT ON touches
WHEN NOT EXISTS (SELECT 1 FROM numbers WHERE key = NEW.obj AND last = NEW.rev)
BEGIN SELECT RAISE(ABORT, '今の更新番号ではない'); END;
CREATE TRIGGER relations_removed BEFORE UPDATE ON relations
WHEN OLD.removed IS NOT NULL OR NEW.removed IS NULL
  OR (NEW.id, NEW.knowledge, NEW.kind, NEW.other, NEW.version, NEW.op_id)
     <> (OLD.id, OLD.knowledge, OLD.kind, OLD.other, OLD.version, OLD.op_id)
  OR NEW.copied_from IS NOT OLD.copied_from
BEGIN SELECT RAISE(ABORT, '一度だけ、外せる'); END;
CREATE TRIGGER evidence_cancelled BEFORE UPDATE ON evidence
WHEN OLD.cancelled IS NOT NULL OR NEW.cancelled IS NULL
  OR (NEW.id, NEW.knowledge, NEW.ref, NEW.cause, NEW.role, NEW.depth, NEW.op_id)
     <> (OLD.id, OLD.knowledge, OLD.ref, OLD.cause, OLD.role, OLD.depth, OLD.op_id)
  OR NEW.excerpt IS NOT OLD.excerpt OR NEW.note IS NOT OLD.note
  OR NEW.copied_from IS NOT OLD.copied_from
BEGIN SELECT RAISE(ABORT, '一度だけ、取り消せる'); END;
CREATE TRIGGER entries_fixed BEFORE UPDATE OF id, body, op_id ON entries
BEGIN SELECT RAISE(ABORT, '書き換えられない列'); END;
CREATE TRIGGER copies_fixed BEFORE UPDATE ON copies
WHEN (NEW.op_id, NEW.kind, NEW.place, NEW.name, NEW.at, NEW.generation, NEW.who)
     <> (OLD.op_id, OLD.kind, OLD.place, OLD.name, OLD.at, OLD.generation, OLD.who)
  OR NEW.done < OLD.done OR (OLD.sha256 IS NOT NULL AND NEW.sha256 IS NOT OLD.sha256)
BEGIN SELECT RAISE(ABORT, '書き終えた印のほかは、書き換えられない'); END;
CREATE TRIGGER scopes_fixed BEFORE UPDATE OF key, op_id ON scopes
BEGIN SELECT RAISE(ABORT, '書き換えられない列'); END;
CREATE TRIGGER scopes_read
BEFORE UPDATE OF their_ai, their_external, generation, reads, checked_at, restored ON scopes
WHEN NEW.reads <> OLD.reads + 1
BEGIN SELECT RAISE(ABORT, '相手の値を書いたら、読んだ回数を一つ進める'); END;
CREATE UNIQUE INDEX events_visibility ON events(op_id, obj) WHERE kind = 'visibility';
CREATE TRIGGER events_visibility_once BEFORE INSERT ON events
WHEN NEW.kind = 'visibility' AND EXISTS (
  SELECT 1 FROM events WHERE kind = 'visibility' AND op_id = NEW.op_id AND obj = NEW.obj)
BEGIN SELECT RAISE(ABORT, '公開範囲の変化は、一つの操作と対象に1件だけ'); END;
CREATE TRIGGER operations_fixed
BEFORE UPDATE OF op_id, name, who, reply, by_kind, by_id, channel, source, at ON operations
BEGIN SELECT RAISE(ABORT, '書き換えられない列'); END;
CREATE TRIGGER operations_input BEFORE UPDATE OF input ON operations WHEN NEW.input IS NOT NULL
BEGIN SELECT RAISE(ABORT, '消去のほかは書き換えられない'); END;
CREATE TRIGGER texts_fixed BEFORE UPDATE OF id, obj, field, op_id ON texts
BEGIN SELECT RAISE(ABORT, '書き換えられない列'); END;
CREATE TRIGGER texts_erased BEFORE UPDATE OF body, erasures ON texts
WHEN NEW.erasures <= OLD.erasures OR instr(NEW.body, '［消去］') = 0
BEGIN SELECT RAISE(ABORT, '消去のほかは書き換えられない'); END;
CREATE TRIGGER source_files_fixed BEFORE UPDATE OF id, version, n, name ON source_files
BEGIN SELECT RAISE(ABORT, '書き換えられない列'); END;
CREATE TRIGGER source_files_erased BEFORE UPDATE OF sha256, bytes, erasures ON source_files
WHEN NEW.erasures <= OLD.erasures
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
CREATE TRIGGER numbers_kept BEFORE DELETE ON numbers
BEGIN SELECT RAISE(ABORT, '消せない表'); END;
CREATE TRIGGER numbers_new BEFORE INSERT ON numbers
WHEN NEW.last > (SELECT number FROM meta)
  OR NEW.last <= (SELECT last FROM numbers WHERE key = NEW.key)
BEGIN SELECT RAISE(ABORT, '使ったことになっていないか、もう使った番号'); END;
CREATE TRIGGER numbers_grow BEFORE UPDATE ON numbers
WHEN NEW.key <> OLD.key OR NEW.last <= OLD.last OR NEW.last > (SELECT number FROM meta)
BEGIN SELECT RAISE(ABORT, '最後に使った番号は、小さくならない'); END;
CREATE TRIGGER meta_number BEFORE UPDATE OF number, floor, note_limit ON meta
WHEN NEW.number < OLD.number OR NEW.floor < OLD.floor OR NEW.note_limit < OLD.note_limit
BEGIN SELECT RAISE(ABORT, '使った番号と上限は、小さくならない'); END;
CREATE TRIGGER meta_automation BEFORE UPDATE OF automation, automation_op ON meta
WHEN NEW.automation_op IS OLD.automation_op
  OR NOT EXISTS (SELECT 1 FROM operations WHERE op_id = NEW.automation_op
                 AND (OLD.automation IS NULL OR name = 'actor automation'))
  OR NOT EXISTS (SELECT 1 FROM actors
                 WHERE id = NEW.automation AND home = 'wmh' AND kind = 'automation')
BEGIN SELECT RAISE(ABORT, '自動処理の担当にできない'); END;

-- 取り込み元。取り外しても残し、同じリポジトリをもう一度登録するときに使う
CREATE TABLE collections(
  id    TEXT PRIMARY KEY CHECK (length(id) = 26),
  repo  TEXT NOT NULL UNIQUE
        CHECK (length(repo) BETWEEN 1 AND 64 AND repo NOT GLOB '*[^a-z0-9._-]*'),
  op_id TEXT NOT NULL REFERENCES operations DEFERRABLE INITIALLY DEFERRED,
  first INTEGER AS (1),
  FOREIGN KEY (id, first) REFERENCES collection_versions(id, version)
    DEFERRABLE INITIALLY DEFERRED
) STRICT;

-- 登録の内容。変えるたびに行を足し、最後の行が今のもの。`version` は外へ出さず、控えから戻すと、控えの続きから
-- 数えるので、`numbers` には入れない。型を先に、この行を最後に書く
CREATE TABLE collection_versions(
  id       TEXT NOT NULL REFERENCES collections DEFERRABLE INITIALLY DEFERRED,
  version  INTEGER NOT NULL CHECK (version >= 1),
  active   INTEGER NOT NULL CHECK (active IN (0, 1)),
  -- リポジトリIDを、人が割り当てたか
  assigned INTEGER NOT NULL CHECK (assigned IN (0, 1)),
  name     TEXT NOT NULL,
  place    TEXT NOT NULL,
  branch   TEXT NOT NULL,
  scope    TEXT NOT NULL CHECK (json_valid(scope)),
  op_id    TEXT NOT NULL REFERENCES operations DEFERRABLE INITIALLY DEFERRED,
  -- 開発を終えたものとして、すべての枝を読むか
  frozen   INTEGER NOT NULL CHECK (frozen IN (0, 1)),
  PRIMARY KEY (id, version),
  FOREIGN KEY (name, id) REFERENCES texts(id, collection) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (place, id) REFERENCES texts(id, collection) DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (branch, id) REFERENCES texts(id, collection) DEFERRABLE INITIALLY DEFERRED
) STRICT;
CREATE TRIGGER collection_versions_next BEFORE INSERT ON collection_versions
WHEN NEW.version <> 1 + (SELECT count(*) FROM collection_versions WHERE id = NEW.id)
BEGIN SELECT RAISE(ABORT, '続きの番号ではない'); END;

-- パスの型。`ai` と `external` を省いた所は、全体の値になる
CREATE TABLE collection_rules(
  id       TEXT NOT NULL,
  version  INTEGER NOT NULL,
  n        INTEGER NOT NULL CHECK (n >= 1),
  pattern  TEXT NOT NULL,
  class    TEXT NOT NULL CHECK (class IN ('design', 'report', 'document')),
  ai       TEXT CHECK (json_valid(ai)),
  external TEXT CHECK (external IN ('none', 'limited', 'public')),
  PRIMARY KEY (id, version, n),
  FOREIGN KEY (id, version) REFERENCES collection_versions DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (pattern, id) REFERENCES texts(id, collection) DEFERRABLE INITIALLY DEFERRED
) STRICT, WITHOUT ROWID;

-- 元か根拠に使った、Gitの文書。コミットの全体なら、パスがない
CREATE TABLE documents(
  id         TEXT PRIMARY KEY CHECK (length(id) = 26),
  collection TEXT NOT NULL REFERENCES collections DEFERRABLE INITIALLY DEFERRED,
  path       TEXT UNIQUE,
  op_id      TEXT NOT NULL REFERENCES operations DEFERRABLE INITIALLY DEFERRED,
  own        TEXT AS ('document/' || id) REFERENCES scopes DEFERRABLE INITIALLY DEFERRED,
  FOREIGN KEY (path, id) REFERENCES texts(id, document) DEFERRABLE INITIALLY DEFERRED
) STRICT;
CREATE INDEX documents_collection ON documents(collection);
CREATE UNIQUE INDEX documents_whole ON documents(collection) WHERE path IS NULL;

-- 使ったコミットごとの、中身の照合値。ファイルを確かめられたときに書く
CREATE TABLE document_commits(
  document  TEXT NOT NULL REFERENCES documents DEFERRABLE INITIALLY DEFERRED,
  commit_id TEXT NOT NULL CHECK (length(commit_id) IN (40, 64) AND commit_id NOT GLOB '*[^0-9a-f]*'),
  blob      TEXT NOT NULL CHECK (length(blob) = length(commit_id) AND blob NOT GLOB '*[^0-9a-f]*'),
  op_id     TEXT NOT NULL REFERENCES operations DEFERRABLE INITIALLY DEFERRED,
  PRIMARY KEY (document, commit_id)
) STRICT, WITHOUT ROWID;

-- ほかの製品の変化を、どこまで読んだか。値を覚えているのに行がなければ、今の位置から始め直す
CREATE TABLE positions(
  product    TEXT PRIMARY KEY CHECK (product IN ('wmh', 'acz')),
  generation TEXT NOT NULL CHECK (length(generation) = 26),
  seq        INTEGER NOT NULL CHECK (seq >= 0),
  -- 相手が控えから戻った後、消したことと公開範囲の変化を、初めからどこまで読んだか。読み終えたら空
  back       INTEGER CHECK (back >= 0),
  -- 読み始めた所。初めて読んだ所か、控えから戻った後か担当を付け替えた後に始め直した所。それより手前の変化は、すべては読んでいない
  since      INTEGER NOT NULL CHECK (since >= 0)
) STRICT;

-- `since` の後の変化に挙がったWMHの記録と、最後に挙がった変化を読み終えた所。索引が、それより手前までしか読んでいなければ、返さない
CREATE TABLE named_records(
  obj TEXT PRIMARY KEY CHECK (obj GLOB 'wmh:*'),
  seq INTEGER NOT NULL CHECK (seq >= 0)
) STRICT, WITHOUT ROWID;

-- 元か根拠に使った記録の、版ごとの、最後に確かめた様子。版のない種類は0。題は持たない
CREATE TABLE record_versions(
  record  TEXT NOT NULL CHECK (record GLOB 'wmh:*' OR record GLOB 'acz:*')
          REFERENCES scopes DEFERRABLE INITIALLY DEFERRED,
  version INTEGER NOT NULL CHECK (version >= 0),
  status  TEXT NOT NULL CHECK (status IN ('ok', 'lost', 'not_found', 'withheld', 'unread')),
  state   TEXT CHECK (state NOT GLOB '*[^a-z_]*'),
  newest  INTEGER CHECK (newest >= 1),
  -- 後の記録で訂正されたか
  corrected INTEGER NOT NULL CHECK (corrected IN (0, 1)),
  -- 相手が控えから戻った後に、初めから読んで分かった、最後に消した日時
  erased    INTEGER CHECK (erased >= 0),
  PRIMARY KEY (record, version)
) STRICT, WITHOUT ROWID;
";

/// あるはずの表の名前
pub(crate) fn tables() -> impl Iterator<Item = &'static str> {
    let own = TABLES.split("CREATE TABLE ").skip(1);
    own.filter_map(|own| Some(own.split_once('(')?.0))
}

/// 全部の表を作るSQL
pub(crate) fn schema() -> String {
    let mut sql = TABLES.to_owned();
    for (table, key) in KEPT {
        let new = key.replace("(", "(NEW.").replace(", ", ", NEW.");
        let new = if new == key {
            format!("NEW.{key}")
        } else {
            new
        };
        // `INSERT OR REPLACE` は、DELETE のトリガを動かさずに行を消すので、入れる前に断る
        sql += &format!(
            "CREATE TRIGGER {table}_kept BEFORE DELETE ON {table}
             BEGIN SELECT RAISE(ABORT, '消せない表'); END;
             CREATE TRIGGER {table}_once BEFORE INSERT ON {table}
             WHEN EXISTS (SELECT 1 FROM {table} WHERE {key} = {new})
             BEGIN SELECT RAISE(ABORT, '使った番号'); END;\n"
        );
    }
    for table in FIXED {
        sql += &format!(
            "CREATE TRIGGER {table}_fixed BEFORE UPDATE ON {table}
             BEGIN SELECT RAISE(ABORT, '足すだけの表'); END;\n"
        );
    }
    for (table, start, columns) in REVISED {
        sql += &format!(
            "CREATE TRIGGER {table}_revised BEFORE UPDATE OF {columns} ON {table}
             WHEN NEW.changed = OLD.changed OR NEW.rev IS NOT
               (SELECT last + 1 FROM numbers WHERE key = '{start}' || NEW.id)
             BEGIN SELECT RAISE(ABORT, '更新番号は、変えた操作ごとに、1つだけ上げる'); END;\n"
        );
    }
    for (part, whole) in PARTS {
        sql += &format!(
            "CREATE TRIGGER {part}_late BEFORE INSERT ON {part}
             WHEN EXISTS (SELECT 1 FROM {whole} WHERE id = NEW.id AND version = NEW.version)
             BEGIN SELECT RAISE(ABORT, '確定した版には足せない'); END;\n"
        );
    }
    for (table, column, key, number) in NUMBERED {
        for event in ["INSERT".into(), format!("UPDATE OF {column}")] {
            let when = event.split(' ').next().unwrap_or_default();
            // もう使った番号は、`numbers` が断る。`numbers` にない対象は、第1版だけはいつでも作れる。新しい
            // 対象かを、DBでは見分けられない
            sql += &format!(
                "CREATE TRIGGER {table}_number_{when} BEFORE {event} ON {table}
                 WHEN {key} IS NOT NULL AND {number} > (SELECT number FROM meta)
                 BEGIN SELECT RAISE(ABORT, '使ったことになっていない番号'); END;
                 CREATE TRIGGER {table}_used_{when} BEFORE {event} ON {table}
                 WHEN {key} IS NOT NULL AND {number} BETWEEN 2 AND (SELECT floor FROM meta)
                   AND NOT EXISTS (SELECT 1 FROM numbers WHERE key = {key})
                 BEGIN SELECT RAISE(ABORT, '控えから戻す前に、使ったかもしれない番号'); END;
                 CREATE TRIGGER {table}_last_{when} AFTER {event} ON {table}
                 WHEN {key} IS NOT NULL
                 BEGIN INSERT INTO numbers(key, last) VALUES ({key}, {number})
                       ON CONFLICT(key) DO UPDATE SET last = excluded.last; END;\n"
            );
        }
    }
    sql
}
