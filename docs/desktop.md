# Desktop guide

The default build opens a native GPUI window. Create a local account and open Personal. Use Settings to add a workspace, revoke folder access or assign a key from the system keychain. Ctrl+L locks Atlas. Restarting reopens the last workspace after offline login.

## Apple Silicon Macs

Unzip the Mac package, move **Atlas** to Applications and open it. This development build uses an ad hoc signature and lacks Apple notarization. If macOS blocks the first launch, check the published SHA-256 digest and use Apple's [instructions for opening a trusted app](https://support.apple.com/en-us/102445).

Create a local password and choose **Personal → Choose folder → Allow read** for a test folder. Open a TXT or DOCX file to read it locally. PDF support needs [Homebrew](https://brew.sh/) Poppler. Run `brew install poppler` in Terminal. Finder launches discover the tools in `/opt/homebrew/bin`.

Atlas uses Metal and stores local data in `~/Library/Application Support/atlas-desktop` by default. Use the internal APFS drive for claims and remote copies. Atlas creates these files by cloning a temporary file on the same volume and refuses to overwrite existing files.

## Build from source

On Apple Silicon, install the Xcode Command Line Tools (`xcode-select --install`), Rust stable and Homebrew Poppler. From the repository root, use `cargo run --locked` to start Atlas or `scripts/package-macos.sh Atlas-macOS-arm64.zip` to create the app bundle.

On Ubuntu with Rust stable, a Vulkan driver and a desktop session with an XDG file chooser, run these commands from the repository root.

```sh
sudo apt install build-essential pkg-config libxkbcommon-x11-dev libfontconfig-dev libwayland-dev libxcb1-dev libx11-xcb-dev poppler-utils
cargo run --locked
```

Run `scripts/check-desktop.sh` to inspect dependency isolation, then `cargo test --locked` for the desktop suite. In a Linux graphical session with an unlocked Secret Service collection, run `cargo test --locked --test keychain -- --ignored` to check key storage. Local state lives in `$XDG_DATA_HOME/atlas-desktop` when set. The Linux default is `~/.local/share/atlas-desktop`.

## Linux package

From the repository root, run `scripts/package-desktop.sh atlas-linux.tar.gz`. Extract on a matching Linux system with X11 or Wayland, Vulkan, xkbcommon-x11, Poppler, a desktop portal and a Secret Service keyring. Inside the extracted folder, run `sha256sum -c SHA256SUMS` and launch `./atlas-desktop`. The package contains a stripped development build and the optional SQL exporter.

For a previous service installation, follow the [migration guide](migration.md). To run the checks on a clean workspace, see [Testing Atlas](testing.md).

### Display compatibility

Use a current Vulkan driver. On our Ubuntu 22.04 VM the default Mesa llvmpipe driver produced a transparent window. On that machine, selecting a different Vulkan driver (SwiftShader) displayed the login and PDF preview. The Wayland client needs xdg-shell version 2 or later. With an older compositor such as Weston 9, try an X11 session.

## Open local files

Select a folder, approve read access and choose a PDF inside it. Search a page for a phrase to see the highlighted line beside the conversation. Tab and Shift+Tab move between actions, Enter selects, Page Up and Page Down scroll history, and Escape closes the menu or sidebar.

For UTF-8 TXT or DOCX, the sidebar numbers lines or Word body paragraphs. **Ask about document** requests permission to send all extracted text up to 48,000 numbered bytes. The file menu offers **Detach** to return to ordinary chat. Previews support up to 64 KiB of text, with DOCX limited to a 15 MiB archive and 4 MiB body XML. The reader extracts plain text from the main document, including table paragraphs, and skips drawings and deleted runs.

## Search and save a playbook

**Search folder** runs locally within the workspace grant. Use **New scan** with an empty draft to list supported documents, or type filters such as `installation | quotes | docx | 2026-01-01 | 2026-12-31` for text, relative path, type and inclusive UTC modification dates. Leave fields blank to omit them. Prefix the whole search with `literal:` to match pipes as text, for example `literal:A001 | Client name | INR 800`. Text search finds the first matching PDF page, TXT line or Word paragraph. **Next gap** shows skipped and failed entries.

**Pause scan** and **Resume saved** use one saved queue per workspace. A new scan replaces the filters and results. Changing or revoking the folder clears them. Resume uses the saved file versions and already listed directories. Start a new scan to include changes. Limits are 4,096 entries per directory and 20,000 queued and processed entries combined. Directories exceeding either bound are reported as gaps.

After a manual scan, choose **Save as playbook** and review the proposed folder, file types, text extraction permission and limits. **Confirm permissions** saves a new version. **View playbook** loads the latest version. Enter fresh filters and choose **Run with draft**. Each run uses the same local coverage report and resume controls. Only the scan checkpoint keeps the individual query, path and dates. Revoking the folder deletes the saved versions.

PDF phrase matching joins wrapped lines within one text block. Blank lines separate blocks, so a phrase split between columns can be missed. Image-only pages need OCR before text search.

## Ask a question

For questions, add an OpenAI, Anthropic or OpenRouter key in Settings. Atlas validates it with that provider before saving. Enter your question, choose **Ask about page**, review the disclosure and choose **Send once**. The provider receives the question and numbered text from the selected page. Auto chooses among the workspace’s assigned starter models. Click the routing control to pin one. Optional Jev routing sends up to 2,000 characters of the question to OpenRouter for classification.

The prototype reserves estimated spend against USD 1 per question and USD 10 per workspace per UTC month. Direct calls use fixed token rates and OpenRouter uses reported cost. An uncertain charge holds its reservation. The desktop currently supports one saved key per provider across workspaces.

Check the included chat context before **Send once**. The selected provider may charge for a request. A plain chat question works with the file detached.

## Memory and chat history

Each workspace has its own local database. Atlas shortens completed turns into local excerpts once they reach 168 hours. A very busy conversation can be shortened earlier to bound the prompt. Open **Memory** to pin a note, replace it with a correction, inspect the original or forget it. Pausing memory and using **Private chat** exclude turns from later recall. **Retained transcripts** lets you inspect and delete saved turns.

To find an earlier message, enter a phrase in the composer and choose **Memory → Find draft in chats**. Atlas searches the current workspace locally, including imported messages. **Previous message** and **Next message** cycle through matches. Use **Next citation** to select a source and **Open** to check the original version. Native citations reopen the cited PDF line, text line or Word paragraph. Private, paused and forgotten turns stay out of search.

## Track an installed-cost decision

The Linux prototype supports one confirmed comparison per workspace. Grant a folder containing three UTF-8 quotes named `A.txt`, `B.txt` and `C.txt`, plus a dedicated `revisions` subfolder. Each offer uses seven lines, whole INR, tax-inclusive scope and an inclusive UTC date. For example, A starts with

```text
Company letterhead
Contractor: A
Revision: 1
Scope (tax included): reception
Base: INR 480000
Installation: included
Valid through: 2027-03-01
```

After a chat answer, select **Keep this decision up to date**, then **Edit choice or criteria**. For example, `A | 500000 | 2 | revisions | Price` selects A with a ₹5,00,000 limit and two days of expiry warning. Select **Review draft**, inspect the clauses and choose **Confirm this baseline**. Add a new text file under the confirmed revision folder with the same contractor and scope, a higher revision and e.g. `Installation: INR 45000`. Choose **Check now** or reopen the workspace. The checker reads at most 32 revision files of up to 64 KiB each and reports gaps on ambiguous terms. Reconfirmation drafts stay in the composer.

## Prepare a local claim sheet

Grant a folder containing `policy.txt` with a single line such as `Per receipt: INR 5000` and a `receipts` subfolder. Use one UTF-8 text file per invoice, e.g. `A001 | Client name | INR 800`. Choose **Claims** and **Prepare or resume claim**. Inspect the sheet, policy and individual sources. Duplicate IDs, unsupported files and amounts outside the policy pause the task for correction.

**Approve CSV creation** authorizes the displayed file in the selected workspace folder. Atlas checks the inputs again and refuses overwrites. A late invoice creates a separate proposed revision. **Save as playbook** stores the built-in workflow version and folder after permission review. Each run requires approval to publish a new sheet. Choose a local filesystem that supports unnamed temporary files. FAT32 cannot publish these exports.

## Optional remote previews

Use a dedicated OpenSSH key and the workspace alias shown in Settings. Configure its HostName, User, IdentityFile and IdentitiesOnly in the local SSH config, and verify and pin the host key before use. On the Linux host, restrict that key to a dedicated account with a forced command such as `restrict,command="/usr/bin/python3 -I /opt/atlas/remote/host.py /private/pair.json"` in authorized_keys. Use a distinct host-owned manifest per key, outside shared folders.

Each manifest maps a random 32-digit lowercase hex ID to an object containing `path` (absolute), `sha256` (lowercase hex) and optional `export` (true allows copying). Remove the entry to revoke access. The host rechecks each chunk. It needs Poppler for PDFs. Enter the ID and a one-based PDF page or DOCX paragraph in the draft and select **Preview remote**. The excerpt expires after 30 seconds. **Save a local copy** publishes the verified original in the displayed folder. Both operations support originals up to 15 MiB. Local writes require a filesystem supporting unnamed temporary files.
