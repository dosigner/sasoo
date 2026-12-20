<div align="center">

<img src="sasoo/docs/assets/logo.png" alt="Sasoo logo" width="96" />

# Sasoo

### Read the paper. Return to the evidence.

An AI research workbench for understanding a paper, checking its figures and tables, and collecting experimental details alongside the original PDF.

<p align="center">
  <a href="sasoo/package.json"><img src="https://img.shields.io/badge/Electron-43-47848F?style=for-the-badge&amp;logo=electron&amp;logoColor=white" alt="Electron 43" /></a>
  <a href="sasoo/frontend/package.json"><img src="https://img.shields.io/badge/React-19-149ECA?style=for-the-badge&amp;logo=react&amp;logoColor=white" alt="React 19" /></a>
  <a href="sasoo/frontend/package.json"><img src="https://img.shields.io/badge/TypeScript-6-3178C6?style=for-the-badge&amp;logo=typescript&amp;logoColor=white" alt="TypeScript 6" /></a>
  <a href="sasoo/frontend/package.json"><img src="https://img.shields.io/badge/Vite-8-646CFF?style=for-the-badge&amp;logo=vite&amp;logoColor=white" alt="Vite 8" /></a>
  <a href="sasoo/frontend/package.json"><img src="https://img.shields.io/badge/Tailwind%20CSS-4-0F766E?style=for-the-badge&amp;logo=tailwindcss&amp;logoColor=white" alt="Tailwind CSS 4" /></a>
  <a href=".github/workflows/release.yml"><img src="https://img.shields.io/badge/Python-3.12-3776AB?style=for-the-badge&amp;logo=python&amp;logoColor=white" alt="Python 3.12" /></a>
</p>

<p align="center">
  <a href="sasoo/backend/requirements.txt"><img src="https://img.shields.io/badge/FastAPI-009688?style=for-the-badge&amp;logo=fastapi&amp;logoColor=white" alt="FastAPI" /></a>
  <a href="sasoo/backend/requirements.txt"><img src="https://img.shields.io/badge/SQLite-003B57?style=for-the-badge&amp;logo=sqlite&amp;logoColor=white" alt="SQLite" /></a>
  <a href="sasoo/frontend/package.json"><img src="https://img.shields.io/badge/PDF.js-C43D2D?style=for-the-badge" alt="PDF.js" /></a>
  <a href="sasoo/frontend/package.json"><img src="https://img.shields.io/badge/Mermaid-C43778?style=for-the-badge&amp;logo=mermaid&amp;logoColor=white" alt="Mermaid" /></a>
  <a href="sasoo/backend/services/model_registry.py"><img src="https://img.shields.io/badge/OpenAI-412991?style=for-the-badge" alt="OpenAI" /></a>
  <a href="sasoo/backend/services/model_registry.py"><img src="https://img.shields.io/badge/Gemini-8861DD?style=for-the-badge&amp;logo=googlegemini&amp;logoColor=white" alt="Gemini" /></a>
</p>

<sub>Development stack. Each badge links to its dependency or model configuration.</sub>

[**Download**](https://github.com/dosigner/sasoo/releases/latest) | [Get started](#get-started) | [Development](#development) | [한국어](README.md)

<img src="sasoo/docs/assets/readme-2026-09-25/paper-connections.png" alt="Purple lines connect a highlighted passage in a paper to a figure and notes. An AI-generated illustration of the reading workflow." width="900" />

</div>

## Keep the source beside the explanation

Sasoo keeps the original paper within reach while you read. Start with the summary, follow questions through each section, and open linked figures and tables to check the evidence. PDFs and analysis results stay in a local library so you can return to them later.

> **About the screenshots:** These development-app captures show the interface included in v1.0.1 (September 25, 2026). They use the Korean UI with saved analysis results; actual content depends on the paper and model settings. Download the latest [v1.3.0 release](https://github.com/dosigner/sasoo/releases/tag/v1.3.0).

<p align="center">
  <img src="sasoo/docs/assets/readme-2026-09-25/workbench-light.png" alt="Sasoo development screen with the original Diffusion Policy PDF on the left and its summary on the right" width="1000" />
</p>

## A paper's workflow

Upload a PDF and start analysis, then move between the explanation and the source as you read. Reopen saved results from your library whenever you need them.

<p align="center">
  <a href="sasoo/docs/assets/architecture-2026-09-25/reading-workflow.en.svg"><img src="sasoo/docs/assets/architecture-2026-09-25/reading-workflow.en.svg" alt="Workflow from PDF upload through context preparation and external AI analysis to reading, evidence navigation, and local storage" width="1000" /></a>
</p>

[Full-size diagram](sasoo/docs/assets/architecture-2026-09-25/reading-workflow.en.svg) | [Explorable HTML](sasoo/docs/assets/architecture-2026-09-25/reading-workflow.en.html)

Diagrams were built with Archify. Download the HTML and open it in a browser to search, zoom, and explore connections. Viewer controls are in English.

## Tools for reading

### Read through questions

The **Summary** covers the problem, prior approaches, mechanism, results, and limitations. Scan the section questions and short answers, then expand the evidence and explanation where you need more detail. The **Reading guide** gathers questions and conditions to check in the paper.

<p align="center">
  <img src="sasoo/docs/assets/readme-2026-09-25/summary-detail.png" alt="Summary detail showing section questions, short answers, and controls to expand the evidence and explanation" width="685" />
</p>

### Open the evidence, then return to your place

Select a linked Figure or Table in the summary to open the source material and its PDF page. **Return to summary** takes you back to where you were reading. Navigation is available for references with a corresponding source item.

<p align="center">
  <img src="sasoo/docs/assets/readme-2026-09-25/evidence-return.gif" alt="Actual app interaction: select a Figure reference in the summary, inspect the figure and original PDF page, then return to the same place in the summary" width="1000" />
</p>

Select a summary reference → inspect the figure and PDF page → return to the summary. Figure previews in this demo use original PDF pages. [View a still image](sasoo/docs/assets/readme-2026-09-25/evidence-source.png).

### Carry experimental details into your next task

The **Recipe** collects experimental steps and parameters, with CSV export. Review each value together with its evidence status and missing information. The **Not verified** labels (`검증 미실행`) in this example mean that no evidence verification has been recorded for those values.

<p align="center">
  <img src="sasoo/docs/assets/readme-2026-09-25/recipe-detail.png" alt="Recipe detail showing parameter names, values, explanations, and labels indicating that evidence verification has not run" width="685" />
</p>

The workbench has six tabs: **Summary, Synthesis, Reading guide, Figures, Tables, and Recipe**. Synthesis brings the main findings together, while chat lets you ask follow-up questions about the paper and analysis. Domain agents adapt explanations for optics (Photon), biology (Cell), deep learning (Neural), and circuits (Circuit). You can extend the agents with Markdown files in the user data directory.

Check AI explanations and extracted values against the paper. A completed analysis or source link does not guarantee accuracy or experimental reproducibility. Analysis based on part of a paper is not a review of the whole source. These screens demonstrate how saved responses are displayed and explored; see [capture provenance and scope](sasoo/docs/assets/readme-2026-09-25/PROVENANCE.md) for details.

## Research use cases

Sasoo helps you trace reported findings and experimental conditions back to the source PDF.

- **Prepare for a journal club** — Open figures and tables linked from the summary to verify the evidence you plan to cite.
- **Compare experimental conditions** — Export parameters from each paper as CSV and check the evidence status for each value.
- **Plan a follow-up experiment** — Identify which conditions you verified in the source and which need further review.

## Get started

1. **Install:** Download the file for your platform from [official GitHub Releases](https://github.com/dosigner/sasoo/releases/latest) and install the app.
2. **Configure:** Enter your provider's API key, then check the selected provider, library location, and automatic analysis setting.
3. **Read your first paper:** Upload a PDF, start analysis, and read the results beside the source. With automatic analysis enabled, an upload may start API requests immediately.

**External AI API charges are separate.** You need an API key with access to the models in use. Free analysis is not guaranteed.

### Downloads

The distribution version is **v1.3.0**. See the [release notes and all files](https://github.com/dosigner/sasoo/releases/tag/v1.3.0) for changes and installers.

| Platform | Official release file | Notes |
| --- | --- | --- |
| macOS Apple Silicon | [DMG](https://github.com/dosigner/sasoo/releases/download/v1.3.0/Sasoo-1.3.0-arm64.dmg) / [ZIP](https://github.com/dosigner/sasoo/releases/download/v1.3.0/Sasoo-1.3.0-arm64-mac.zip) | Unsigned and unnotarized |
| Windows x64 | [Installer EXE](https://github.com/dosigner/sasoo/releases/download/v1.3.0/Sasoo-Setup-1.3.0.exe) | Unsigned; SmartScreen may warn |

Official Linux and Intel Mac binaries are not available. A Linux source build command exists, but Linux is outside the distribution support listed above.

### Changes in v1.3.0

This minor release expands paper reading, selection-aware chat, and analysis completion checks.

- Use a terminology dictionary and contextual definitions alongside the reading guide. Hovering over a term does not send an AI request.
- Send selected PDF text and page ranges to chat, and ask questions before analysis when source text is ready.
- Check required stage outputs and visualization plan identity, while distinguishing partial results, failures, and unknown costs.
- Preserve table and equation context, and check image descriptions for swapped equation roles and HTML for incomplete responses.
- Separate report assembly and visualization selection rules into modules with contract tests.

Saved results remain available, but older outputs that do not satisfy the new completion checks can appear as partial or failed. Visualization cache identity now includes source and PDF evidence, so an explicit regeneration request can make new paid requests instead of reusing older caches. Completion does not establish scientific correctness.

See the [detailed release notes](sasoo/docs/03-release/v1.3.0.md). Earlier cost-recording fixes are described in [v1.2.2](sasoo/docs/03-release/v1.2.2.md).

<details>
<summary>If macOS blocks the app</summary>

Move `Sasoo.app` from the official release to `/Applications`. Use the following command only if Gatekeeper blocks that app and you have checked its source.

```bash
xattr -dr com.apple.quarantine /Applications/Sasoo.app
```

If needed, right-click the app in Finder and choose **Open**. This removes quarantine protection; it does not verify the publisher or replace Apple signing or notarization. Do not use it on third-party copies.

</details>

<details>
<summary>If Windows shows a SmartScreen warning</summary>

Run the installer EXE from the official release. An unsigned build may appear as an unknown publisher. Choose **More info → Run anyway** only after checking the official download source.

</details>

## API keys and costs

Choose OpenAI or Gemini in Settings. If only one provider has a saved key, the app selects the available provider. A saved key can still fail because of billing, permissions, or model access restrictions.

| Provider | Get an API key | Features |
| --- | --- | --- |
| OpenAI | [OpenAI API keys](https://platform.openai.com/api-keys) | Paper analysis, chat, figure explanations, concept illustrations |
| Gemini | [Google AI Studio](https://aistudio.google.com/apikey) | Paper analysis, chat, figure explanations |

v1.3.0 defaults to OpenAI with `gpt-6-luna` for text analysis. Images in mixed visualizations use OpenAI `gpt-image-2.5-flare` and `gpt-image-2.5-sunburst` regardless of the analysis provider, so an OpenAI API key is required. See the [model registry](sasoo/backend/services/model_registry.py) for stage assignments and reasoning levels, and [model IDs](sasoo/backend/services/models.py) for the exact configuration.

Costs shown in Settings are **estimates** based on reported usage and the rates registered in the app. They may differ from provider invoices. Missing usage does not mean a request was free.

## Data and privacy

**Files are stored locally; AI processing uses external APIs.** PDFs and analysis results are saved in your local library. Analysis and chat send the required material to the selected provider; image generation for mixed visualizations sends its material to OpenAI.

| Task | Material that may be sent to external APIs |
| --- | --- |
| Paper analysis | Original PDFs, extracted text, figure and table images |
| Chat / figure explanations | Questions, relevant source and analysis content, target images |
| Concept illustrations | Descriptions derived from analysis and generation requests |

OpenAI analysis in the development source attaches the original PDF as `input_file`; Gemini analysis can also upload PDFs to the provider. Local Java extraction may be followed by external transmission for AI processing. Generated concept illustrations are distinct from original paper figures.

Use documents you are allowed to transmit and review the provider's data policy. API keys are encrypted locally, with the encryption key held in the OS credential store, such as macOS Keychain or Windows Credential Manager. Legacy `.sasoo_key` values migrate when possible. Keys that cannot migrate or have been revoked must be entered again.

## Development

The app lives in `sasoo/`. Electron runs the React/Vite interface and a local FastAPI backend, with SQLite and filesystem storage. PDF extraction uses the Java-based OpenDataLoader.

### System architecture

The diagram connects the local interface, analysis engine, storage, and external AI providers. Documents are stored locally; AI features send the required content to external APIs.

<p align="center">
  <a href="sasoo/docs/assets/architecture-2026-09-25/system-architecture.en.svg"><img src="sasoo/docs/assets/architecture-2026-09-25/system-architecture.en.svg" alt="Architecture connecting Electron, React, FastAPI, PDF extraction, local storage, and external AI providers" width="1000" /></a>
</p>

[Full-size diagram](sasoo/docs/assets/architecture-2026-09-25/system-architecture.en.svg) | [Explorable HTML](sasoo/docs/assets/architecture-2026-09-25/system-architecture.en.html)

### Analysis pipeline

After preparing the PDF context, the app runs the main analysis stages in this order. Screening results determine the domain agent used for the paper.

<p align="center">
  <a href="sasoo/docs/assets/architecture-2026-09-25/analysis-pipeline.en.svg"><img src="sasoo/docs/assets/architecture-2026-09-25/analysis-pipeline.en.svg" alt="Analysis stages: screening, citations, visual analysis, recipe extraction, and deep dive" width="1000" /></a>
</p>

[Full-size diagram](sasoo/docs/assets/architecture-2026-09-25/analysis-pipeline.en.svg) | [Explorable HTML](sasoo/docs/assets/architecture-2026-09-25/analysis-pipeline.en.html)

This diagram shows the order of the main stages. Stages may be skipped or interrupted depending on the paper and run state. Synthesis and additional visualizations are generated separately. See [analysis_execution.py](sasoo/backend/services/analysis_execution.py) for the execution logic.

### Code relationships

Explore functions and modules in the [Graphify HTML graph](graphify-out/graph.html) and [extraction report](graphify-out/GRAPH_REPORT.md). The scan covers 294 source files and 16 documents, excluding generated diagrams and bundled Java documentation. The report records extraction gaps and the limits of merging relationships into an undirected graph.

### Run locally

Local development uses Node.js 22.13 or later, pnpm 10 and rustup. The [Rust toolchain](rust-toolchain.toml) pins Rust 1.94.1. The commands below build Rust with native PDF support and start Vite and Electron.

```bash
git clone https://github.com/dosigner/sasoo.git
cd sasoo/sasoo
pnpm install --frozen-lockfile
pnpm dev
```

Development data persists in `Sasoo-Rust-Development` under the app data directory. Set `SASOO_RUST_ISOLATED_ROOT` to reuse an existing marked development library. Startup stops on Rust errors. PDF upload and extraction run locally. Model analysis requires a matching replay bundle or explicit approval for that PDF.

For the Python backend, Python tests or packaging, also prepare the environment below. Set `JAVA_HOME` or `SASOO_JAVA_HOME` to select Java 21 for Python PDF extraction.

```bash
python3.12 -m venv backend/.venv
source backend/.venv/bin/activate
python -m pip install -r backend/requirements.txt -r backend/requirements-test.txt pyinstaller
SASOO_DEV_BACKEND=python pnpm dev
```

These commands use a macOS/Linux shell. In Windows PowerShell, create the environment with `py -3.12 -m venv backend/.venv` and activate it with `.\backend\.venv\Scripts\Activate.ps1`.

<details>
<summary>Tests and packaging</summary>

Run from `sasoo/`:

```bash
pnpm --dir=frontend test
pnpm --dir=frontend tsc --noEmit
pnpm --dir=frontend lint
pnpm test:unit
```

Run backend tests with the Python virtual environment activated:

```bash
cd backend
python -m pytest services api models
cd ..
```

```bash
pnpm build:mac:release  # Run on macOS.
pnpm build:win:release  # Run on Windows.
```

Plain `pnpm build` does not rebuild the backend. The platform release commands include backend packaging and artifact checks. Development GUI checks, scientific source review, and installed package checks are separate requirements. Producing a Windows installer does not establish that the app works on a Windows machine.

See the [release checklist](sasoo/docs/03-release/release-checklist.md) and [release workflow](.github/workflows/release.yml) for packaging details.

</details>

## Contributing

- **Report a bug** — Include your operating system, Sasoo version, and steps to reproduce in a [GitHub issue](https://github.com/dosigner/sasoo/issues/new). Add a link to a sample PDF if you can share it publicly.
- **Suggest a feature or share a use case** — Describe the task you used Sasoo for and what would improve it in a [GitHub issue](https://github.com/dosigner/sasoo/issues/new).
- **Update code or documentation** — Follow the [development guide](#development). Explain why you made the change and how you verified it in your pull request.

## License

Sasoo is distributed under the [MIT License](./LICENSE).
