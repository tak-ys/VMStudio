# VMStudio

[日本語](README.ja.md)

VMStudio is a Windows app for running [smolvm](https://github.com/smol-machines/smolvm), a lightweight VM tool, without having to learn its commands. It's a personal project, not an official smolvm app. VMStudio is not affiliated with or endorsed by VMware or Broadcom.

**This is an early version, and updates may break compatibility.**

## Download

Download `VMStudio-0.1.0-windows-x86_64.zip` from the [latest release](https://github.com/tak-ys/VMStudio/releases/latest). There is no installer.

**The executable isn't signed.** Windows can't verify the publisher, so it may show a warning when you start it. It may not run at all on a work PC or with Smart App Control turned on. Don't turn off Windows security features to run it. If your organization blocks it, stop and ask your administrator.

1. In PowerShell, check that the ZIP's SHA-256 matches the one on the release page. If it doesn't, don't extract the ZIP.

       Get-FileHash .\VMStudio-0.1.0-windows-x86_64.zip -Algorithm SHA256

2. Extract the ZIP.
3. Run `vmstudio-gui.exe` from the extracted folder.

To try the UI with sample data, without smolvm, run this in the extracted folder:

    .\vmstudio-gui.exe --simulate

![VM list and details](assets/readme/machines-en.png)

## Features

- Create, start, stop and delete VMs, and see their state
- Checkpoints: save a VM and create new VMs from the saved point
- Branching: freeze a VM and create child VMs from it
- Templates for VM settings
- Set the disk size when creating a VM, and increase it later
- Open a running VM's shell in a new terminal window
- CPU and memory usage of running VMs
- Turn network access on or off for a stopped VM
- Limit a new VM to what you choose (Claude Code, Codex, GitHub, npm, PyPI, crates.io) and hosts you add, and see which connections smolvm denied
- Recovery after a crash: unfinished operations are checked against smolvm on the next start
- English and Japanese UI (follows the Windows display language)

| Checkpoints | Branching |
|---|---|
| ![Checkpoints of a VM, each with a button to create a new VM from it](assets/readme/checkpoints-en.png) | ![Confirmation shown before branching a VM, explaining that the source VM will be frozen](assets/readme/branch-en.png) |

The screenshots use sample data.

## Design choices

- VMStudio itself is meant to stay light. Idle memory has a 50 MB limit, and there's no WebView. Version 0.1.0 used about 46 MB when connected to smolvm 1.46.5 and about 49 MB with 50 sample VMs (private bytes on one development PC, not counting the VMs or smolvm). The executable is about 15 MB.
- When VMStudio can't tell what state a VM is in, it says "Unknown" rather than guessing.
- Before you delete or branch a VM, it tells you what will be lost or frozen.
- VMStudio uses smolvm to manage VMs, so the same limits apply. It doesn't try to work around them.
- VMStudio runs without administrator rights and installs no background service.

## Requirements

| Item | Requirement |
|---|---|
| OS | Windows 11 x64 |
| Privileges | Standard user (no administrator rights needed) |
| Prerequisite | Windows Hypervisor Platform (WHP) enabled. If it's off, an administrator has to enable it and restart the PC |
| smolvm | A Windows executable, registered in Settings. Tested with 1.46.5 |

Download the Windows x86_64 ZIP from the [smolvm releases page](https://github.com/smol-machines/smolvm/releases) and extract each version into its own folder. In Settings, click Browse to register the executable, then select the version you want and apply. VMStudio asks the executable for its version.

VMStudio keeps its VMs in its own location, so the list is empty the first time you start it. VMs in smolvm's default location don't appear, but you can still use them from the smolvm CLI.

If you use the smolvm CLI to add deny rules (such as `--deny-cidr`) to a VM in VMStudio's storage, VMStudio can't see them because smolvm doesn't report them. Turning that VM's network off and on again in VMStudio can remove the rules, so manage the network settings of those VMs from the CLI.

## Using Claude Code or Codex in a VM

Select **Claude Code** or **Codex** when you create a VM to allow the hosts needed to install it, sign in and chat. You install it and sign in inside the VM.

1. For Claude Code, give the VM at least 4096 MiB of memory.
2. Install the tools the installers need. On smolvm's built-in Alpine image, add `dl-cdn.alpinelinux.org` under Additional destinations, then run `apk add --no-cache bash ca-certificates curl` in the VM's terminal. You can remove that host afterwards.
3. In the VM's terminal, install the one you want. The second line lets you start it by name in new terminals too.

   Claude Code:

   ```sh
   curl -fsSL https://claude.ai/install.sh | bash
   ln -s "$HOME/.local/bin/claude" /usr/local/bin/claude
   ```

   Codex:

   ```sh
   curl -fsSL https://chatgpt.com/codex/install.sh | sh
   ln -s "$HOME/.local/bin/codex" /usr/local/bin/codex
   ```

4. For Claude Code, start `claude` and open the URL it shows in your browser to sign in. For Codex, sign in with `codex login --device-auth`, then start `codex`. Turn on device code sign-in in your ChatGPT security settings first. On a workspace account, an administrator may have to allow it.

Installing, signing in with a subscription account and one chat all worked on the built-in image. API keys, plugins and MCP servers haven't been tested. If something can't connect, check the host names under Denied connections.

Your sign-in stays in the VM, and in any checkpoint or branch you make after signing in. Sign out when you're done.

## Using GitHub from a VM

Select **GitHub** when you create a VM to allow connections to `github.com` and `api.github.com`. That's all VMStudio does: you sign in inside the VM, and VMStudio never receives your token.

1. Install `git` and `gh` in the VM. On smolvm's built-in Alpine image, add `dl-cdn.alpinelinux.org` under Additional destinations, then run `apk add --no-cache git github-cli ca-certificates` in the VM's terminal. You can remove that host afterwards. Other images need different hosts.
2. On GitHub, create a [fine-grained personal access token](https://github.com/settings/personal-access-tokens/new) limited to the repositories you want to use, with a short expiration. Give it read and write access to Contents and Pull requests, and read access to Actions.
3. In the VM's terminal, run `gh auth login --hostname github.com --git-protocol https`, choose to paste a token, and paste it.

Cloning, pushing, creating a pull request and reading a CI result with `gh run list` all worked with this setup. `gh pr checks` didn't work with this kind of token. To read CI logs you need more hosts, starting with `results-receiver.actions.githubusercontent.com`. Signing in through a browser hasn't been tested.

**Anything running in the VM can use this sign-in.** `gh` stores the token in the VM as plain text. If an AI agent follows malicious instructions, it could leak the token or change any repository the token can write to. To limit the damage:

- Use a token limited to the repositories you need. Signing in through a browser usually grants access to all of your repositories.
- Create checkpoints before you sign in. Checkpoints and branches made afterwards contain the token.
- Delete the token on GitHub when you are done. Clearing the GitHub checkbox only blocks new connections. It doesn't sign you out or revoke the token. You can't clear it if GitHub is the only item the VM is allowed to use.

## Other GUIs for smolvm

There are other GUIs for smolvm, and one of them may suit you better depending on your OS and what you need. This list is based on their public repositories as of 2026-12-30, and there may be others.

| Project | Platforms | Description |
|---|---|---|
| [Smol Studio](https://github.com/smol-machines/smol-studio) | macOS (Apple Silicon), Linux x86_64 | The official desktop app from the smolvm developers, centered on containers |
| [SmolVM Desktop (atomicdotdev)](https://github.com/atomicdotdev/smolvm-desktop) | macOS, Linux, Windows (build from source) | Desktop app for machines, images, packs, volumes and guest files |
| [SmolVM Desktop (43622283)](https://github.com/43622283/smolvm-desktop) | Linux and Windows installers; macOS from source | Based on the project above, updated for smolvm 1.45 |
| [SmolVM Manager](https://github.com/evemarco/smolvm-manager) | Linux host | Web-based manager |

VMStudio focuses on Windows, on checkpoints and branching, and on an English and Japanese UI.

VMStudio is a separate app rather than a fork of Smol Studio, because it centers on managing VMs instead of containers. Supporting backends other than smolvm has been part of the plan from the start. For now it only supports smolvm, and there's no decision yet on which backends to add or when.

## Building

Requirements:

- Rust 1.100.0 (pinned in `rust-toolchain.toml`; rustup installs it automatically)
- Visual Studio C++ build tools (MSVC) with the Windows SDK
- Python 3 for the release build script
- Node.js, only to run the contract tests

Run from the repository root:

```powershell
# Basic CI checks (CI also runs others, such as cargo deny)
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked

# Contract tests for smolvm output
node --test contracts/smolvm/fixtures.test.cjs
```

Release build:

```powershell
# Builds with source paths remapped and checks the exe for local paths
python tools/release.py build
if ($LASTEXITCODE) { throw "release build or path check failed" }

.\target\release\vmstudio-gui.exe                                   # set the smolvm.exe path on first start
.\target\release\vmstudio-gui.exe --smolvm C:\path\to\smolvm.exe    # use this path for this run only
.\target\release\vmstudio-gui.exe --simulate                        # three simulated VMs, no smolvm needed
```

`python tools/release.py check <exe>` re-checks an existing build. It prints counts per category and exits with 1 if anything is found, or 2 on a build or check error. Build only the product (`-p vmstudio-gui`) for release: building it together with the component gallery makes Cargo merge the Slint features of both.

Component gallery for development (shows the product's Slint components with sample data):

```powershell
cargo run --locked -j1 -p vmstudio-gallery --features gallery
```

## Where data is stored

| Data | Location |
|---|---|
| Settings | `%APPDATA%\VMStudio\settings.json` |
| Templates | `%APPDATA%\VMStudio\templates.json` (simulation mode uses the `simulation` subfolder) |
| Operation journal | `%LOCALAPPDATA%\VMStudio\journal.jsonl` |
| Checkpoints | `%LOCALAPPDATA%\VMStudio\checkpoints\`. Deleting a VM in VMStudio also deletes its checkpoints. |
| VMs | 1.35.4 keeps `%LOCALAPPDATA%\VMStudio\smolvm`. Other versions use `%LOCALAPPDATA%\VMStudio\vm\<version>` |

When you restrict network destinations, smolvm 1.46.5 needs a VM storage path of at most 69 bytes in UTF-8. With the default Windows profile layout, that leaves 27 bytes for your user folder name. A longer path can prevent the VM from starting. This limit does not depend on the VM name.

## Repository layout

| Path | Contents |
|---|---|
| `crates/domain` | States, operations and input validation (no side effects) |
| `crates/app` | Use cases, locks, pre-checks, crash recovery |
| `crates/journal` | Operation journal (in-memory and file) |
| `crates/backend-sim` | Deterministic simulated backend with fault injection |
| `crates/backend-smolvm` | smolvm CLI adapter |
| `crates/proc-win` | Windows process launch, identification and recovery |
| `crates/gui` | Slint GUI |
| `contracts/` | Schemas and recorded smolvm output used by the tests |

## How this project is developed

The product owner, [tak-ys](https://github.com/tak-ys), decides who VMStudio is for, what goes into it, which risks are acceptable and when it's ready to release. AI agents (Claude Code and Codex) write the specifications, code and tests, and review each other's work.

Please open an issue for bugs and feature requests. Pull requests aren't accepted. If you find a vulnerability, follow [SECURITY.md](SECURITY.md) instead of opening an issue.

## License

Licensed under the [Apache License, Version 2.0](LICENSE). The GUI uses [Slint](https://slint.dev) under the Slint Royalty-free License 2.0; VMStudio shows the `AboutSlint` notice on its settings page. Dependency licenses are checked with `cargo deny check licenses`.

See [THIRD-PARTY-NOTICES.txt](THIRD-PARTY-NOTICES.txt) for the Windows product’s dependency licenses and attributions. Regenerate it on Windows with `python tools/third_party_notices.py`.
