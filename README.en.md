# Knowledge Broker Poseidon (KBP)

[日本語](README.md)

A command-line tool that turns knowledge gained from experience and source material into a form that can be reused when it is needed. It can be used by people alone or together with AI agents. It shows the knowledge that applies to the task at hand, and lets you go from a short summary down to the evidence and the original source.

**Under development. For now it can only create a space, register actors, capture notes and read them back, keep a ledger of sources, tools and skills, register Git repositories as collections of documents and index them, create and change knowledge by accepting proposals, show the knowledge that applies to a task, search knowledge, sources and documents by words, open what it finds step by step, make, check and restore backups, and tell other products when sharing settings or the state of proposals change. It can put copies of the records of retired products into the ledger, check their files, search them by words, open them and resolve old references to them. It can also search and open the reports and documents of WMH.**

```sh
kbp version
kbp init --admin-name "<your name>"
kbp actor add --as "name:<your name>" --name "<actor name>" --kind agent
kbp actor list
kbp capture --as "name:<your name>" --body "<note>" --basis <entry or source it is based on>
kbp entry list
kbp entry drop <entry>... --reason "<why>" --as "name:<your name>"
kbp source add --as "name:<your name>" --class tool --title "<name>" --summary "<purpose>" --place "<where it is>"
kbp source version <source@current version> --as "name:<your name>" --input <file>
kbp source list --class tool
kbp archive add --as "name:<your name>" --place <absolute path of the folder of copies> --ai allow,codex=deny
kbp archive verify
kbp proposal template --target <knowledge@version>
kbp proposal check --file <proposal file>
kbp proposal add --as "name:<your name>" --file <proposal file>
kbp proposal revise <proposal@current version> --as "name:<your name>" --file <proposal file>
kbp proposal withdraw <proposal@current version> --as "name:<your name>"
kbp proposal list
kbp proposal show <proposal>
kbp proposal accept <proposal@current version> --expect <rev> --as "name:<your name>" --for human
kbp proposal return <proposal@current version> --expect <rev> --reason "<why>" --as "name:<your name>" --for human
kbp proposal reject <proposal@current version> --expect <rev> --reason "<why>" --as "name:<your name>" --for human
kbp evidence add <knowledge@current version> --ref <reference> --role support --depth checked --as "name:<your name>" --for human
kbp example add <knowledge@current version> --show <title of a task> --as "name:<your name>"
kbp example test
kbp inbox --as "name:<your name>" --for human
kbp mark add <knowledge> --reason "<why>" --as "name:<your name>"
kbp mark clear <knowledge> --reason "<why>" --as "name:<your name>"
kbp visibility <entry, source, knowledge or proposal>... --ai allow,codex=deny --reason "<why>" --as "name:<your name>" --for human
kbp match --title "<title of the task>" --purpose "<purpose>" --scope "<scope>"
kbp kinds
kbp show <entry, source, knowledge or proposal>...
kbp resolve <reference>...
kbp links <reference>...
kbp backup create --as "name:<your name>"
kbp backup list
kbp backup verify <backup id>
kbp backup restore --as "name:<your name>" --for human --backup <backup id> --dry-run
kbp redact --match - --dry-run --as "name:<your name>" --for human < <file with only the text to erase>
kbp export --as "name:<your name>" --to <absolute path of a new file>
kbp collection add --name "<collection name>" --place <absolute path of the repository root> --branch main --ai allow,codex=deny --as "name:<your name>" --for human
kbp collection edit <collection name> --name "<new name>" --as "name:<your name>" --for human
kbp collection remove <collection name> --as "name:<your name>" --for human
kbp collection freeze <collection name> --as "name:<your name>" --for human
kbp collection list --as "name:<your name>" --for human
kbp sync
kbp search <words>
kbp open <reference> --level 3
```

`kbp --help` lists the operations, and `kbp <operation> --help` shows the options of one (in Japanese).

`entry list` shows the notes no accepted proposal has used yet; `--state used` and `--state dropped` show the rest. Accepting a proposal marks the entries it is based on as used, and `entry drop` marks those that will not be used.

`source add` puts a tool, skill, paper, video, audio, image or file into the ledger. It never reads the file itself; write your home folder as `<home>`. `source version` takes all the fields again and makes a new version; older versions stay readable. Without `--ai`, a new version keeps the value of the one before, and only a person (`--for human`) can make it looser.

`archive add` puts a folder of copies of the records of retired products ([format](docs/archive-format.md), in Japanese) into the ledger. Only a person can do this, and `--ai` is required. If any file disagrees with the list or the format, or holds what looks like a secret, nothing is added. The same files are placed in `main/ocean/archive/` and `main/ocean/backups/archive/` under the data root. Copies appear only in `source list --class archive`. `archive verify` compares the placed files with the ledger and returns what is missing or changed, with how to put it back. Database backups do not hold these files, so run it after a restore.

`collection add` registers a branch of a Git repository as a collection of documents. Only a person can do it, and `--ai` is required. `rules` in `--input` give a class and, if needed, a visibility for each path pattern (for example `{"pattern": "docs/design/**", "class": "design", "ai": {"all": "deny"}}`); without them, a built-in list is used. Clones and worktrees count as the same repository. Files in a registered repository can be used as `--basis` and as evidence, written `git:<repository ID>@<commit>:<path>`. Their visibility comes from the registration; making it stricter reaches everything based on them. While the repository cannot be read, a proposal can be saved but not accepted.
`collection freeze` marks the collection of a repository whose development has ended as frozen (`--undo` removes the mark; only a person can do either). The next `sync` reads every local branch once, and its documents appear among the past records of `search`, with the branch name for documents that are not on the registered branch and the number of differing versions on other branches.

`sync` reads the Markdown files in the latest commit of each registered branch and updates the index. It reads only what changed, and tells how many documents were added, changed and removed, and why any were left out. Give collection names to read only those. If a collection cannot be read, its documents stay as they were. `--rebuild` reads everything again.

`search <words>` looks through knowledge, current documents (indexed documents and the ledger of sources) and past records, in separate groups. It returns what contains every word; if nothing does, it divides the sentence into words and returns what contains some of them. Narrow it with `--in`, `--class` or `--collection`. Collections last checked more than ten minutes ago are read again first, for up to three seconds. Past records (the copies put in with `archive add`) can be searched once `sync` has read them. `open` shows a copy section by section (`#line=10-20`). `resolve` and `open` also take references of the retired products (`wp:`, `ad:`, `w-…`, `x-…`) and return the current reference. Run and work IDs are also looked up from the path and the first lines of documents classed `report`. Old references cannot be used as evidence, `basis` or in `[Quote]`.

`open <reference>` opens knowledge, entries of the ledger and indexed documents step by step. `--level` 1 is the heading, 2 the summary and the table of contents (the default), 3 a section, 4 the evidence and 5 the original. `next` lists what can be opened after that, with its level and size, ready to pass on. Choose a section with a reference from the table of contents (`#sec=<heading>` or `#line=<first>-<last>`). A reply holds up to 16 KB of text; read on with `--after`, or pass `--all`. For a source or a document, level 4 lists the knowledge that cites it. The original of a source is outside KBP, so only the place is shown. Documents in older commits can be opened too; if the present one differs, `current` in the heading gives its reference.

`proposal check` reports every mechanical check and saves nothing; `proposal add` refuses a proposal that fails any of them. The Markdown format is in chapter 4 of [docs/detail.md](docs/detail.md); `--input` takes the same fields as JSON. The checks include whether each `[Quote] 「…」（reference）` in the body, and each excerpt, is really in the original; those that cannot be compared yet are listed in `not_checked_at`. If evidence names lines (`#line=10-20`) or a heading (`#sec=<heading>`) and gives no excerpt, the text is copied from there. Both also list up to five pieces of similar knowledge. `proposal template --target` returns a version of knowledge in that format, ready to edit; fill in `about` and `reason`. `proposal list` shows open and returned proposals, and `resolve` gives the title, state and `rev` of one.

A new piece of knowledge or a revision can also add synonyms (abbreviations, English names, other spellings) for the topics it lists, one topic per line under `words`: `- {"topic": "撮影日", "add": ["撮った日", "EXIF"]}`. `match` uses them once the proposal is accepted, and cancelling the adoption removes them. A synonym belongs to one topic only. It is not used for a reader who may not see the proposal that added it, and nothing says that it exists.

To remove or move a synonym, or to change the words that pick a kind of work, write a proposal with `action: words`. Its `words` take rows such as `{"topic": "撮影日", "add": ["撮った日"], "remove": ["日時"]}` or `{"work": "fix", "add": ["治す"], "remove": ["直し"]}`. Words are removed before others are added, so one proposal can move a synonym from one topic to another. Someone else has to accept it, and only a person can when a synonym is taken from a topic used by knowledge of high impact.

Examples say for which tasks a piece of knowledge should appear (`show`) and should not (`hide`). A new method needs at least one of each. `example add <knowledge@current version> --show <title of a task>` or `--hide` adds one later, and an agent can do this alone. To remove one, write a `link` proposal with the id shown by `show` under `remove_examples`; someone else has to accept it.

Accepting a proposal tries every example, and is refused if one that worked would stop working; `missing` lists them. If the reader may not see the example, it only says that there is one. An example that already fails when it is added is kept, and the knowledge gets a review mark (`example`). `example test` lists the examples that fail now, or every example of the knowledge you name. `proposal check`, `add` and `show` try only what the reader may see.

`proposal show` returns a whole proposal: each changed field before and after, the reason, the evidence, the mechanical checks, similar knowledge, whose decision it needs (`needed`), and who decided what, when and why (`decisions`). It also opens proposals that are already decided, and older versions (`<proposal>@1`). Parts the reader may not see are left empty, and their names are listed in `hidden`.

`proposal accept` applies a proposal to the knowledge; `proposal return` and `proposal reject` need a reason. `--expect` is the `rev` of the proposal you looked at, and the operation is refused if the proposal or its knowledge has changed since. `proposal add --accept` writes and accepts a proposal in one operation, and leaves nothing if it cannot be accepted; `evidence add` does the same for one piece of evidence. An agent cannot accept its own proposal, except for a small typo fix or a change that only adds evidence or examples. Only a person (`--for human`) can weaken knowledge with high impact, or settle a conflict without new evidence.

When a person answered in a conversation, an agent can record that decision for them: add `--decided-by <person>` and `--source <reference to where it was said>` (for a conversation, `acz:thread/<id>#turn=<n>`) to `proposal accept`, `return` or `reject`. `decisions` then shows who decided, who recorded it and where it was said, and `proxy` stays `unreviewed` until the person checks it. Only a person's decision can be recorded this way. Naming yourself makes it your own decision, not a record for someone else. What only the person may do (`review`, `export` and so on), and loosening visibility, cannot be recorded for them.

The person checks these records with `review --input <file>`, where the file holds `{"items": [{"record": "<record in decisions>", "action": "cancel", "reason": "<why>"}]}`; `confirm` accepts the record as it is. Up to 50 records can be confirmed at once; a cancellation is sent alone. Cancelling an adoption puts the knowledge back as it was and returns the proposal. If later changes prevent that, nothing is removed, and the `not_restored` warning says what has changed, and the knowledge gets a review mark.

`inbox` lists what waits for you: proposals only a person can accept, and decisions recorded in your name that you have not checked. When knowledge with high impact is hidden from an AI provider, a proposal to restore it appears here too: accept it to undo the change, or reject it to keep the knowledge hidden. Only a person can do either, and it cannot be recorded for them. There is one such proposal per knowledge; kbp revises or withdraws it as things change, so nobody can return, revise or withdraw it. If accepting a proposal would narrow who may read the knowledge, before and after show that too. Each item is at most 2 KB, so long text is cut with "…"; `proposal show` has all of it.

Review marks show that knowledge needs another look. Adding counter-evidence (`counter`) or a conflict between two pieces of knowledge (`conflict`), a stricter value on something it was written from (`scope`), or an example that fails when it is added or after a cancellation (`example`), marks it automatically, and `mark add` lets anyone mark it with a reason (`manual`). `show` lists the kinds in `marks`, and the reason, who and when in `mark_notes`. `mark clear` removes them, all or one `--kind`; revising the knowledge does not. A mark that comes from evidence, knowledge or a proposal the reader may not see is not shown to that reader, and `mark clear` removes only the marks the reader can see.

Nothing that ties to an item from the other side shows either when the reader may not see it: not in `has_conflict`, in whether an entry was used, in `updated_at`, or in the order of search results. Only `rev` may move. When such a tie leaves the decision to a person, accepting is refused with `needs_person` and no reason.

`visibility` makes `--ai` (which AI providers may read it) and `--external` stricter. Anyone can do this, and the reason is optional. The change also reaches everything written from it, and the reply lists what changed. The `restore_proposed` warning says that a person will be asked whether to restore knowledge with high impact; the same happens whenever knowledge ends up narrower than what a person agreed to, whether by an adoption, a replacement or a cancellation. What a person hides directly, narrows by accepting a proposal, or declines to restore, with `--for human`, counts as agreed and is not asked about again. Without a version, it covers every version of the knowledge, source or proposal; with one, only that version. Making knowledge stricter also covers the proposals that made those versions, because they hold the same text (loosening the knowledge does not loosen them). A person (`--for human`) can loosen an entry, a source or a proposal; only the version named, or else the current one, becomes looser. To loosen knowledge, write a proposal with `action: scope`; only a person can accept it. Accepting applies just the difference from the value at the time of writing, so a provider denied since then stays denied.

`match` picks topics, their synonyms and other words from the title, purpose and scope of a task, and returns up to ten headings of knowledge that applies, with the reasons. `match` means that a topic and the kind of work both fit; `check` means that something does not fit or is not known. You can also name the kinds of work (`--works`, listed by `kinds`) and the topics (`--topics`). It never says that there is knowledge the reader may not see. Instead of setting restricted knowledge apart, it warns with `conversation_stricter` when the conversation can no longer be sent to some provider.

`show` and `resolve` also open knowledge (`kbp:knowledge/<id>`) and proposals (`kbp:proposal/<id>`); without a version, the current one. `links` returns the entries, knowledge and proposals that use a reference, one row for each way it is used; for knowledge, only the current version and evidence that has not been cancelled. Evidence that points at something the reader may not see is left out, and not counted. Any other reference to such a thing, for example what replaced a piece of knowledge, is left out too, and the name of its field is listed in `hidden`. `links` refuses a reference the reader may not see, without saying whether anything uses it.

`show`, `resolve`, `links`, `source list` and `proposal list` return only what every AI provider may see, unless you name the reader with `--for` (for example `ai:claude`, or `human` together with `--as`) or with the environment variable `KBP_FOR`. When `KBP_FOR` is anything but `human`, every change made with `--as <a person>`, including `capture`, is refused with `needs_person`; act as an agent and record the person's decision with `--decided-by`. A list narrowed with `--class`, `--state` or `--action` does not say how many items it withheld. `--dry-run` works with every changing operation except `init`: it shows the result and saves nothing. For a restore, it shows what would be lost. A version lost by a restore is reported as `lost`, and its number is never used again. `export` writes every row of every table to a new file as JSON Lines, whatever each entry may be sent to, so only a person can use it. Add `--json` to get a single JSON object on standard output.

To connect to Work Manager Hades, pass its administrator and an automation actor: `kbp init --admin wmh:actor/<id> --automation wmh:actor/<id>`. KBP asks `wmh` for the kind of each actor and, before every change, whether the one making it is still active. It uses the absolute path in `wmh` of `kbp.toml`, or else looks in `PATH`. One run of `kbp` waits for `wmh` for 2 seconds in all, unless `peer_wait_seconds` says otherwise.

If WMH is restored from a backup made before that automation actor existed, KBP can no longer ask it anything. Create an automation actor in WMH again, and have an administrator of WMH run `kbp actor automation --actor wmh:actor/<new automation id> --as wmh:actor/<administrator id> --for human`. KBP then reads all its WMH records again, and takes over whatever was restricted or erased there in the meantime.

Reports, documents, artifacts, goals, questions and tasks of WMH can then be used as the basis or the evidence of what you write, and quoted. Once any is used, every reply to an AI first reads what has changed in WMH. When a record there may be sent to fewer providers, whatever was written from it is withheld from the others from that reply on. When it gets a new version, loses its acceptance, is corrected or is lost, knowledge that cites it directly is marked for review. After a redaction in WMH or ACZ, KBP checks excerpts against the original and removes those that are gone. While it checks, KBP hides the excerpts from AI and `index` readers and includes a `stale_source` warning. If WMH or ACZ reports a visibility change, KBP hides affected material from AI and `index` readers until it can verify the new value. During an outage with no such notice, KBP uses the last verified values and warns the reader.

Turns of a conversation in Agent Commander Zeus (ACZ, `acz:thread/<id>#turn=12-15`, up to 200 turns) can be used in the same way when `acz` is found through `kbp.toml` or `PATH`. What an agent writes while its origin (`KBP_SOURCE` or `--source`) points at a turn is also tied to that turn: if the turn may later be sent to fewer providers, so may whatever was written in it, even if the turn was not cited. It is not loosened again when the turn is. What a person writes, and decisions recorded for a person, are not affected.

`sync` reads the accepted reports, the records that ended in failure or interruption, and the current documents of WMH into the index; no collection needs to be registered. They appear among the documents of `search` (narrow with `--collection WMH`, `--class report` or `--class document`). `open` reads them down to level 3; level 5 returns the reference to open with `wmh show`. After the first read, `search` and `open` read what has changed before answering, so a withdrawn acceptance, an erased text or a tightened visibility takes effect from the next reply.

`redact` erases text that was written by mistake. Only a person can do it, and it cannot be undone; what is erased becomes `［消去］`. With `--match -`, give the text on standard input (never as an argument, which would stay in the shell history). It is erased however it is spelled (line ends, JSON escapes, percent-encoding) from entries, knowledge, proposals, sources, names, the index, archived copies and every backup. `--target <version of an item>` erases its whole body and keeps the title; for an archived copy, `#line=` selects records. Look first with `--dry-run`: `found` is what would be erased, and `outside` is what KBP cannot reach. Text of up to three characters, or of fewer than eight digits, also needs `--count` with the total of `count`. If `pending` is true, something is still left in the places under `remaining`; send the same operation id again, or make any other change, to continue. What was sent to an AI, the original conversation or file, and backups copied elsewhere are not erased, so revoke the secret itself.

`changes --after <position>` lists, oldest first, what changed in sharing settings, erased text and the state of proposals. It gives references, never titles or text, so that a product holding copies knows what to read again. Without `--after` it returns only the current position; pass the returned `position` next time. `--type` narrows the kinds, and `--wait <seconds>` waits until there is something to tell. After a restore it refuses with `resync`: read everything again, then start from the current position.

The documents are written in Japanese. Start with [docs/design.md](docs/design.md) and [docs/detail.md](docs/detail.md). To report a bug, see [CONTRIBUTING.md](CONTRIBUTING.md).

## License

Apache License 2.0. Copyright haku-noir.
