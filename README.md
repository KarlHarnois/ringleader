# Ringleader

[![CI](https://github.com/KarlHarnois/ringleader/actions/workflows/ci.yml/badge.svg)](https://github.com/KarlHarnois/ringleader/actions/workflows/ci.yml)
[![Version](https://img.shields.io/github/v/tag/KarlHarnois/ringleader?label=version&color=orange)](https://github.com/KarlHarnois/ringleader/tags)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue)](LICENSE)
[![Nix flake](https://img.shields.io/badge/nix-flake-5277C3?logo=nixos&logoColor=white)](#install)
[![Homebrew](https://img.shields.io/badge/homebrew-tap-FBB040?logo=homebrew&logoColor=white)](#install)

Ringleader is a tmux session manager for Claude Code and opencode. Each session runs an agent in its own git worktree and branch, or in the repo's main checkout. Ringleader's TUI lists the sessions grouped by repo and shows how each one is doing.

![Ringleader TUI listing sessions grouped by repo, with a Claude Code session in the preview](docs/screenshot.png)

Ringleader runs on Linux and Apple Silicon macOS.

## Install

**Install Ringleader with [Homebrew](https://brew.sh) on Apple Silicon macOS:**

```sh
brew install KarlHarnois/tap/ringleader
```

**Install Ringleader with [Nix](https://nixos.org/download/):**

```sh
nix profile add github:KarlHarnois/ringleader
```

**If your Nix is older than 2.30, run `nix profile install` instead of `nix profile add`.**

Both installs bring Ringleader's own tmux and git, and leave yours untouched.

## First run

**Run `ringleader` in a directory that holds your repos.** The command opens the TUI. If no config exists, the command writes a commented config with Claude Code and opencode as agents.

Sessions run on Ringleader's own tmux server. The server ignores your tmux config, and its sessions do not show in your `tmux ls`. Ctrl-Q detaches you from a session and returns you to the TUI or the shell you attached from. Ctrl-Space opens a menu of session actions.

**To change the TUI's colors, write a `theme.toml` file as [docs/theme.md](docs/theme.md) describes.**

## CLI

```
ringleader
ringleader list [--json]
ringleader new --name <n> --repo <r> [--agent <a>] [--base-branch <b> | --main-checkout] [--plan] [--prompt <text> | --prompt-file <path|->] [--lock-timeout <seconds>] [--json]
ringleader delete <name>... [--force | --if-impact <json>] [--forget] [--lock-timeout <seconds>] [--json]
ringleader attach <name>
ringleader send <name> (<prompt> | --prompt-file <path|->) [--json]
ringleader rename <old> <new> [--lock-timeout <seconds>] [--json]
ringleader restart (<name>... | --all) [--lock-timeout <seconds>] [--json]
ringleader stop (<name>... | --repo <r>) [--lock-timeout <seconds>] [--json]
ringleader repo add <path> [--name <n>] [--base-branch <b>] [--lock-timeout <seconds>]
ringleader repo remove <name> [--lock-timeout <seconds>]
ringleader repo list [--json]
ringleader agent list [--json]
ringleader doctor [--json]
ringleader version [--json]
```

Every command accepts `--config <path>` and `--log-level <level>`.

## Exit codes

| Code | Meaning |
|---|---|
| 0 | success |
| 1 | invalid input or any other failure |
| 2 | no session or `[[repos]]` entry with the given name |
| 3 | conflict with existing state |

A command given several names exits with the code of the first name that failed.

Conflicts with existing state include these:

- a taken name or branch
- a running session
- a delete that would lose work
- a held lock
- a `send` to a stopped session, to an agent on a permission prompt or another dialog, or to an agent away from its prompt

Under `--json`, the envelope holds a top-level `error` only when the whole command fails. Its `error.code` is one of these:

| Code | Exit code |
|---|---|
| `invalid` | 1 |
| `not-found` | 2 |
| `conflict` | 3 |
| `unmeasurable` | 3 |
| `would-lose-work` | 3 |
| `timed-out` | 1 |
| `lock-held` | 3 |
| `failed` | 1 |

A batch command that fails for one name exits with that name's code and holds an `error` element for that name in `result.results`.

## Skills

Unless an agent's config turns them off, each Claude Code and opencode session gets these skills:

| Skill | What it does |
|---|---|
| `managing-ringleader-sessions` | starts and prompts other sessions, and manages them through the CLI |

Claude Code lists each skill as `/ringleader:<skill>`.
