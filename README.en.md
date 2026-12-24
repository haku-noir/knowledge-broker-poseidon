# Knowledge Broker Poseidon (KBP)

[日本語](README.md)

A command-line tool that turns knowledge gained from experience and source material into a form that can be reused when it is needed. It can be used by people alone or together with AI agents. It shows the knowledge that applies to the task at hand, and lets you go from a short summary down to the evidence and the original source.

**Under development. For now it can only create a space, register actors, capture notes and read them back, keep a ledger of sources, tools and skills, write proposals to change knowledge, and make, check and restore backups. Proposals cannot be accepted yet, so there is no way to create knowledge.**

```sh
kbp version
kbp init --admin-name "<your name>"
kbp actor add --as "name:<your name>" --name "<actor name>" --kind agent
kbp actor list
kbp capture --as "name:<your name>" --body "<note>" --basis <entry or source it is based on>
kbp source add --as "name:<your name>" --class tool --title "<name>" --summary "<purpose>" --place "<where it is>"
kbp source version <source@current version> --as "name:<your name>" --input <file>
kbp source list --class tool
kbp proposal template --target <knowledge@version>
kbp proposal check --file <proposal file>
kbp proposal add --as "name:<your name>" --file <proposal file>
kbp proposal revise <proposal@current version> --as "name:<your name>" --file <proposal file>
kbp proposal withdraw <proposal@current version> --as "name:<your name>"
kbp proposal list
kbp show <entry or source>...
kbp resolve <reference>...
kbp links <reference>...
kbp backup create --as "name:<your name>"
kbp backup list
kbp backup verify <backup id>
kbp backup restore --as "name:<your name>" --for human --backup <backup id> --dry-run
kbp export --as "name:<your name>" --to <absolute path of a new file>
```

`kbp --help` lists the operations, and `kbp <operation> --help` shows the options of one (in Japanese).

`source add` puts a tool, skill, paper, video, audio, image or file into the ledger. It never reads the file itself; write your home folder as `<home>`. `source version` takes all the fields again and makes a new version; older versions stay readable. Without `--ai`, a new version keeps the value of the one before, and only a person (`--for human`) can make it looser.

`proposal check` reports every mechanical check and saves nothing; `proposal add` refuses a proposal that fails any of them. The Markdown format is in chapter 4 of [docs/detail.md](docs/detail.md); `--input` takes the same fields as JSON. Both also list up to five pieces of similar knowledge. `proposal template --target` returns a version of knowledge in that format, ready to edit; fill in `about` and `reason`. `proposal list` shows open and returned proposals, and `resolve` gives the title and state of one. Showing its full content, accepting and rejecting are not there yet.

`show` and `resolve` also open knowledge (`kbp:knowledge/<id>`; without a version, the current one). `links` returns the entries, knowledge and proposals that use a reference, one row for each way it is used; for knowledge, only the current version and evidence that has not been cancelled. Evidence that points at something the reader may not see is left out, and not counted.

`show`, `resolve`, `links`, `source list` and `proposal list` return only what every AI provider may see, unless you name the reader with `--for` (for example `ai:claude`, or `human` together with `--as`). `--dry-run` works with every changing operation except `init`: it shows the result and saves nothing. For a restore, it shows what would be lost. A version lost by a restore is reported as `lost`, and its number is never used again. `export` writes every row of every table to a new file as JSON Lines, whatever each entry may be sent to, so only a person can use it. Add `--json` to get a single JSON object on standard output.

To connect to Work Manager Hades, pass its administrator and an automation actor: `kbp init --admin wmh:actor/<id> --automation wmh:actor/<id>`. KBP asks `wmh` for the kind of each actor and, before every change, whether the one making it is still active. It uses the absolute path in `wmh` of `kbp.toml`, or else looks in `PATH`.

The documents are written in Japanese. Start with [docs/design.md](docs/design.md) and [docs/detail.md](docs/detail.md). To report a bug, see [CONTRIBUTING.md](CONTRIBUTING.md).

## License

Apache License 2.0. Copyright haku-noir.
