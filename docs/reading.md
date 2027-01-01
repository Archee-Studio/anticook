# How it reads your quota

`cook` asks each tool through its own command line. It never opens a file that holds a login. It does read two kinds of settings: `.claude.json`, to see if an account was used, and for `cook doctor` the settings of Claude Code and Codex.

| Tool | Asks | Account folders |
| --- | --- | --- |
| Claude Code | `claude auth status --json`, then one `get_usage` request to `claude -p`, or `claude -p "/usage"` when it does not know that | `~/.claude`, and every `~/.claude-NAME` |
| Codex | `codex app-server`: `account/read` and `account/rateLimits/read` | `~/.codex`, and every `~/.codex-NAME` |
| Antigravity | `agy usage --json`, `agy login --status`, and `agy acp` for the plan | `~/.gemini`, and every `~/.gemini-NAME` |
| Colab | `colab usage`, `colab sessions` and `colab status` when something is on, and `colab whoami` once a day | the CLI's own, and every `~/.colab-NAME` |

A Claude folder that other account folders link into holds shared files, so it is not listed as an account. Claude is asked without your settings, so your hooks don't run. Those your company manages still apply.

These are documented: [`claude auth status`](https://code.claude.com/docs/en/cli-reference), [`/usage` as a prompt](https://code.claude.com/docs/en/agent-sdk/typescript), [`codex app-server`](https://learn.chatgpt.com/docs/app-server), [`agy usage --json`](https://antigravity.google/docs/cli/commands/usage), [`agy login --status`](https://antigravity.google/docs/cli/reference), [`agy acp`](https://antigravity.google/docs/ide/extensions/acp) and the [Colab CLI](https://github.com/googlecolab/google-colab-cli). `get_usage` and `colab whoami` are not, so they may stop working. Then `/usage` takes over for the first, and the email is missing for the second.

A banked Codex reset is only read. You [use one yourself](https://help.openai.com/en/articles/20001498), with `/usage` in Codex.

Antigravity names its plan only when a session opens, so once a day `cook` opens an empty one and removes it again.

News about resets comes from [codex-resets.com](https://codex-resets.com) and [codex.lunarwerx.com](https://codex.lunarwerx.com), fetched with `curl`. Nothing about you is sent.

## When it asks

The list opens at once with the last answers. Every account is then asked in the background, at most twelve at a time: the top rows first, then the ones nearest to the row you are on. A slow account fills its own row while you work.

An answer is good for five minutes. Start `cook` again within that time and it asks nothing. Leave it open for longer, and the next key asks again.

You can close `cook` at any time. A tool it has just asked is left to finish, because it may be saving a renewed login at that moment.

## Light and dark

`cook` asks your terminal for its background color every two seconds and follows it. Every color is one of your terminal's own, so it fits the theme you have.

## What it remembers

`~/.local/state/anticook`, or `%LOCALAPPDATA%\anticook` on Windows, holds your last mode, your last account, the account and the GPU you picked for Colab, the rates it measured, the names you gave, the last answers, and when a run on Colab was started. `cook doctor --fix` keeps there what it moved aside, so `--undo` can bring it back. The answers contain your email address, so only you can read the files.
