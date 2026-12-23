# Knowledge Broker Poseidon (KBP)

[日本語](README.md)

A command-line tool that turns knowledge gained from experience and source material into a form that can be reused when it is needed. It can be used by people alone or together with AI agents. It shows the knowledge that applies to the task at hand, and lets you go from a short summary down to the evidence and the original source.

**Under development. For now it can only create a space, register actors, capture notes, and make, check and restore backups; it does not handle knowledge yet.**

```sh
kbp version
kbp init --admin-name "<your name>"
kbp actor add --as "name:<your name>" --name "<actor name>" --kind agent
kbp actor list
kbp capture --as "name:<your name>" --body "<note>" --basis <entry it is based on>
kbp backup create --as "name:<your name>"
kbp backup list
kbp backup verify <backup id>
kbp backup restore --as "name:<your name>" --for human --backup <backup id> --dry-run
```

`--dry-run` only shows what a restore would lose. Drop it to restore. Add `--json` to get a single JSON object on standard output.

The documents are written in Japanese. Start with [docs/design.md](docs/design.md) and [docs/detail.md](docs/detail.md). To report a bug, see [CONTRIBUTING.md](CONTRIBUTING.md).

## License

Apache License 2.0. Copyright haku-noir.
