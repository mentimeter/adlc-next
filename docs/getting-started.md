# Try a first change

This guide takes you from nothing to one pull request made by `adlc-next`.
Plan about 15 minutes for setup. The run itself takes 15 to 50 minutes.

Use a small repository and a small request for your first run.

## What you need

| Need | Details |
|---|---|
| A computer | macOS on Apple silicon, or Linux (x64 or arm64). Windows and Intel Macs are not supported. |
| Tools | git, curl 7.54 or newer, the [GitHub CLI](https://cli.github.com) (`gh`), and [OpenCode](https://opencode.ai) 2.x. |
| A repository | A Rust or TypeScript repository on GitHub that you can push to. A fork is fine. |
| For TypeScript | Node 24, with `typescript` as a development dependency. |
| For Rust | The repository's Rust toolchain. |
| A signing key | A GPG or SSH key that signs your git commits, which GitHub shows as **Verified**. |
| An AI key | A [Vercel AI Gateway](https://vercel.com/ai-gateway) key, for the AI reviewers. |

You can also use OpenChamber connected to an OpenCode server.
Install everything on the server, not in the client.

## 1. Install the binary

Download the latest pre-release from the [releases page](https://github.com/mentimeter/adlc-next/releases).
Pick the file for your computer:

| Computer | File name ends with |
|---|---|
| macOS, Apple silicon | `aarch64-apple-darwin` |
| Linux, arm64 | `aarch64-unknown-linux-musl` |
| Linux, x64 | `x86_64-unknown-linux-musl` |

Download `SHA256SUMS` from the same release. Then, in the download folder, check the file and install it:

```sh
ASSET=adlc-next-0.1.0-alpha.6-aarch64-apple-darwin   # the exact file name you downloaded
grep -F "  $ASSET" SHA256SUMS | shasum -a 256 --check
mkdir -p ~/.local/bin
install -m 755 "$ASSET" ~/.local/bin/adlc-next
export PATH="$HOME/.local/bin:$PATH"
```

Go on only if the check prints `OK`. On Linux, you can use `sha256sum --check` instead of `shasum -a 256 --check`.
Add the `export` line to your shell profile, so that new shells find the binary.

> **macOS may block the binary.** The binary is not signed by Apple. After you verify the download, remove the
> quarantine flag: `xattr -d com.apple.quarantine ~/.local/bin/adlc-next`.

<details>
<summary>Build from source instead</summary>

With stable Rust, in a clone of this repository:

```sh
cargo build --release --locked
install -m 755 target/release/adlc-next ~/.local/bin/adlc-next
```

</details>

## 2. Set up signing and keys

**Signing.** You sign each plan that you approve with your normal git signing key.
GitHub must show your signed commits as **Verified**.

1. Set `user.signingkey` and `gpg.format` in git for your key.
2. Add the public key to GitHub as a **signing key**. An SSH authentication key alone is not enough.
3. Set `user.email` to an email address that is verified on your GitHub account. A GitHub `noreply` address does not
   work.

A key that needs a touch or a passphrase for each signature is safer. Then no other program can approve in your name.

**GitHub.** Sign in with the GitHub CLI:

```sh
gh auth login
```

**AI key.** Set `AI_GATEWAY_API_KEY` in the environment of the shell or app that starts OpenCode.
Set it in a safe way, for example from your password manager. Do not commit it.

> An app that you start from the Dock or a launcher may not see your shell profile.
> Start OpenCode from a terminal where the key is set.

## 3. Run doctor

In your repository, run:

```sh
adlc-next doctor
```

Doctor installs or updates the OpenCode plugin and two skills. Then it checks your machine.

- Run doctor a second time. A healthy install ends with `OK`.
- Read every line. A missing tool prints `missing` and a fix, but doctor still exits with zero.
- Restart OpenCode after doctor installs or updates the plugin.

[Troubleshooting](troubleshooting.md#read-doctors-output) explains each line.

## 4. Prepare the repository

Install the repository's dependencies and run its tests once. For example, run `npm ci` and then `npm test`.
A cold first build can use up a step's time budget.

Then add the `adlc-next` settings:

```sh
adlc-next init
```

Init writes `.adlc/config.json`. It finds your test command, signing settings and model settings.
It adds only the settings that are missing, and it never commits anything.

Open `.adlc/config.json` and check it:

- `test.command` must run your tests. If init found more than one, keep one.
- If init skipped signing, set `signing.emailDomain` to the domain of your signing email, in lowercase.

**Commit `.adlc/config.json` before you start a run.** A change to it during a run adds extra checks.

## 5. Ask for a change

Make a new branch. Do not work on the default branch. Then, in OpenCode, type:

```text
/adlc-next <request>
```

Say what to change and how you will know it is done. For example:

```text
/adlc-next Keep line breaks in the slide subtitle. Done when a subtitle with a newline renders two lines.
```

While the run works:

- The session title shows the request and the current step. `⏳` means the run waits for you.
- Answer questions in the prompt that the chat shows. A plain chat message is not an answer.
- If the chat stops, or you close OpenCode, type `/adlc-next` on the same branch to continue.

## 6. Approve the plan

Some changes need your approval: sensitive code, changes that are hard to undo, and unclear requests.
For these, OpenCode shows an approval prompt with the plan.

1. Read the plan. The part you approve is the top of `spec.md`: why, what "done" means, the choices you can see,
   and what is out of scope.
2. Pick **Approve** to sign the plan with your git key, or **Change** to ask for edits.

You can also approve in a terminal:

```sh
adlc-next approve
```

The agent cannot approve for you. The part of `spec.md` below the `---` line is for engineers.
Your approval does not cover it.

## 7. Review the pull request

After the checks pass, the core signs a certificate and pushes the branch. The agent opens a pull request.

`adlc-next` never merges. Review the pull request yourself, as you would review a colleague's work.

## Optional: verify pull requests in CI

The pull request gate checks the certificate of a pull request. Run it in CI with the binary from your base branch:

```sh
adlc-next verify --base origin/main --head HEAD --pr 123 --repo owner/name --mode enforce
```

It needs `GITHUB_TOKEN` with read access to the repository and write access to pull requests.
It posts one status comment on the pull request.
See [how it works](how-it-works.md#the-pull-request-gate) for what it checks.

## Useful commands

| Command | What it does |
|---|---|
| `adlc-next status` | Shows where the run is and who it waits for. |
| `adlc-next dashboard` | Lists your runs and shows which ones wait for you. |
| `adlc-next approve` | Signs the plan of the open run. |
| `adlc-next stop` | Stops the open run on this branch. Type `stop` to confirm. |
| `adlc-next report` | Prints a diagnostic bundle, with secrets removed, for a bug report. |
| `adlc-next settings` | Shows your settings. See [configuration](configuration.md). |

## Next steps

- If a run stops, see [troubleshooting](troubleshooting.md).
- To change settings, see [configuration](configuration.md).
- To understand the parts of the system, see [how it works](how-it-works.md).
