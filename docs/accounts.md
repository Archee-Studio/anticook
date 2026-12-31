# More than one account

Choose **new account** at the end of the list, pick the tool with the left and right arrows, type a name and press Enter. `cook` makes one new folder and opens the tool's own login. When you are done, you are back in the list.

| Tool | New folder | How it stays apart |
| --- | --- | --- |
| Claude Code | `~/.claude-NAME` | `CLAUDE_CONFIG_DIR` |
| Codex | `~/.codex-NAME` | `CODEX_HOME`, with the login kept in that folder |
| Antigravity | `~/.gemini-NAME` | `--gemini_dir`, with the login kept in that folder |

A new folder starts without your settings, skills and history. `cook name codex main work` changes what an account is called in the list. Delete hides an account that is signed out, and leaves its folder as it is.

## Your other logins

A new account never uses a folder that is already there, and `cook` never signs anything out.

Antigravity needs more care, because it keeps one login in the keychain for every folder. `cook` starts an added account with `AGY_CLI_FORCE_FILE_TOKEN_STORAGE`, which Google does not document and may change. On macOS the login also runs in a sandbox that can't reach the keychain, so if the setting ever stops working, the new login fails and the old one stays. On Linux and Windows there is only the setting. After each login `cook` checks that your main account is still the same person.

## The rules of the tools

- `cook` starts the tool you installed, unchanged. You sign in on the tool's own page.
- It never opens, copies or sends a login, and it calls no private address of Anthropic, OpenAI or Google.
- You choose each account yourself. It never moves work to another account when one is empty.
- It is for your own accounts. Sharing or reselling a plan is against the rules of [Anthropic](https://code.claude.com/docs/en/legal-and-compliance) and [Google](https://antigravity.google/terms).

None of these pages says how many plans one person may have. Anthropic writes that its limits assume ordinary, individual use, so read them before you add a lot of accounts.

## When something is wrong

`cook doctor` checks each tool, each account and the variables that take over a login, and exits with 1 if there is something to fix. It prints no email and no key, so you can paste it into an issue.
