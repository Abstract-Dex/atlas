# Atlas [![CI](https://github.com/Abstract-Dex/atlas/actions/workflows/ci.yml/badge.svg)](https://github.com/Abstract-Dex/atlas/actions/workflows/ci.yml)

Atlas is a **desktop prototype for Linux and Apple Silicon Macs**. Search PDFs, TXT and DOCX files offline, check answers against original documents and track changes to quotes. Add a provider key when you want AI answers.

![Atlas benchmark showing a search for eastern plots beside the highlighted passage in the sample PDF](docs/images/desktop-pdf.png)

## Try it offline

Open [Atlas on your Mac](docs/desktop.md#apple-silicon-macs) or install the [build prerequisites](docs/desktop.md#build-from-source) and run `cargo run --locked` from the repository root.

<img align="right" width="255" src="docs/images/desktop-account.png" alt="Create a local account with a password of at least eight characters">

1. Create a local account and open **Personal**.
2. Click **Choose folder**, select `tests/fixtures` and click **Allow read**.
3. Open `sample.pdf` with **Select PDF, TXT or DOCX**.
4. Type `eastern plots` and click **Find**. Look for the yellow highlight on page 1.

<br clear="right">

## Where your data goes

```mermaid
flowchart LR
    folder[Approved folder] --> app[Atlas desktop] --> view[Local search and preview]
    app <--> db[(Workspace history)]
    app -->|Send once| ai[OpenAI, Anthropic or OpenRouter]
```

Each workspace keeps its own history and seven-day summaries. Review the text and context before sending a question. Optional Jev routing shares part of the question with OpenRouter.

## Track a quote

After a chat answer, choose **Keep this decision up to date** to [compare three contractor quotes](docs/desktop.md#track-an-installed-cost-decision). Atlas flags changes and leaves the choice to you.

```mermaid
flowchart LR
    a[Confirm quote A] --> b[Add revised quote]
    b --> c[Check price and expiry] --> d[Review changed clauses]
```

[Desktop guide](docs/desktop.md) · [Test walkthrough](docs/testing.md) · [Migration and rollback](docs/migration.md) · [Legacy service and APIs](docs/legacy-service.md) · [Development](docs/development.md)

[MIT](LICENSE) · Vendored PDF.js and Chart.js retain their own licenses in `assets/vendor/`.
