# Testing Atlas

Use an Apple Silicon Mac or a Linux desktop with Vulkan and a file chooser. Follow the [build instructions](desktop.md#build-from-source) first. These steps use disposable files and a separate local account. Keep the same shell open to reuse the test directory.

## Make a sample workspace

Run from the repository root in Bash.

```sh
demo=$(mktemp -d)
demo=$(cd "$demo" && pwd -P)
mkdir "$demo/files" "$demo/files/receipts" "$demo/files/revisions"
cp tests/fixtures/sample.pdf "$demo/files/"
echo 'Per receipt: INR 5000' > "$demo/files/policy.txt"
echo 'A1 | Client | INR 800' > "$demo/files/receipts/a.txt"
echo 'B1 | Studio | INR 600' > "$demo/files/receipts/b.txt"
echo "$demo/files"
XDG_DATA_HOME="$demo/data" cargo run --locked
```

Create a local account with at least eight password characters. In **Personal**, click **Choose folder**, select the printed folder and click **Allow read**. In the Mac file chooser press **Shift+Command+G** to paste the path.

## Offline checks

| Try this | Expected result |
| --- | --- |
| Open `sample.pdf`, type `eastern plots` and choose **Find**. | The sidebar highlights the sentence about moisture on page 1. |
| Replace the message with `INR`. Choose **Search folder → New scan**. | Three text files match. Use **Open match** to inspect one. |
| Choose **Save as playbook → Confirm permissions**. Choose **View playbook**, enter `Studio` and select **Run with draft**. | The saved search now finds only `receipts/b.txt`. |
| Choose **Claims → Prepare or resume claim** and then **Refuse**. | The preview totals ₹1,400. Refusing leaves the folder without a CSV. |
| Prepare the claim again and choose **Approve CSV creation**. Repeat preparation. | One CSV contains both invoices and the total. Use the Mac's internal APFS volume or a Linux filesystem supporting unnamed temporary files. |
| Create a workspace under **Settings → New workspace**. Then choose **Switch workspace**. | The new workspace starts without the folder. Personal retains its permission. |
| Press **Ctrl+L**, unlock, close the app and rerun the last command above. | Your password unlocks the last workspace. **Search folder → Resume saved** restores the latest scan. |
| In Personal, select **Settings → Revoke folder** and then grant it again. | The previous search and its saved playbook are gone. |

## Optional paid question

Add one key in **Settings** with your system keyring unlocked. Atlas contacts the provider to check the key. Open the sample PDF and type “What did the second survey find?” Choose **Ask about page**. Review the selected provider, document and included context. **Cancel** dismisses the request. **Send once** may incur provider charges.

Compare the reply with the sentence on page 1. For a cited answer, use **Memory → Find draft in chats** with a phrase from the question, then **Open** to inspect the cited line. A reply without a verified citation shows **No cited evidence**.

## Repeatable checks from source

The quote test advances a simulated clock by two weeks, adds ₹45,000 installation to quote A and checks the ₹25,000 overrun, B’s expiry and the original choice. It uses a saved test answer and needs no provider key. For manual tracking, use the [seven-line quote format](desktop.md#track-an-installed-cost-decision).

```sh
cargo test --locked fortnight_revision_expiry_and_suppression
scripts/check-desktop.sh
cargo test --locked
python3 -B remote/test_host.py
cargo fmt -p atlas-desktop --check
cargo clippy --locked --all-targets -- -D warnings
cargo build --locked
```

The system keychain test runs separately in a graphical session with an unlocked Secret Service collection.

```sh
cargo test --locked --test keychain -- --ignored
```

See [development notes](development.md) for the long-chat benchmark and [migration checks](migration.md) for imports.
