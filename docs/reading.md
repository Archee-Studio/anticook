# How it reads your quota

`cook` asks each tool through its own command line. It never opens a login file.

| Tool | Asks | Account folders |
| --- | --- | --- |
| Claude Code | `claude auth status --json`, then `claude -p "/usage"` | `~/.claude`, and every `~/.claude-NAME` |
| Codex | `codex app-server`: `account/read` and `account/rateLimits/read` | `~/.codex`, and every `~/.codex-NAME` |
| Antigravity | `agy usage --json`, `agy login --status`, and `agy acp` for the plan | `~/.gemini`, and every `~/.gemini-NAME` |
| Colab | `colab usage`, `colab sessions` and `colab status` when something is on, and `colab whoami` once a day | the CLI's own, and every `~/.colab-NAME` |

A Claude folder that other account folders link into holds shared files, so it is not listed as an account. Claude is asked without your settings, so your hooks don't run.

Antigravity names its plan only when a session opens, so once a day `cook` opens an empty one and removes it again.

News about resets comes from [codex-resets.com](https://codex-resets.com), [codex.lunarwerx.com](https://codex.lunarwerx.com) and [reset-tracker.com](https://reset-tracker.com), fetched with `curl`. Nothing about you is sent.

## When it asks

The list opens at once with the last answers. Every account is then asked in the background, at most eight at a time: the top rows first, then the ones nearest to the row you are on. A slow account fills its own row while you work.

An answer is good for five minutes. Start `cook` again within that time and it asks nothing. Leave it open for longer, and the next key asks again.

Closing `cook` stops the questions it still has open, except the ones to Colab. That CLI may be saving a renewed login at that moment, so it is left to finish.

## Light and dark

`cook` asks your terminal for its background color every two seconds and follows it. The backgrounds are those of One Dark and One Light. `COOK_THEME=light` or `COOK_THEME=dark` settles it. On Windows it is dark unless you say otherwise.

## What it remembers

`~/.local/state/anticook`, or `%LOCALAPPDATA%\anticook` on Windows, holds your last mode, your last account, the names you gave and the last answers. The answers contain your email address, so only you can read the files.
