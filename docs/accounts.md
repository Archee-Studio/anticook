# More than one account

Choose **new account** at the end of the list, pick the tool with the left and right arrows, type a name and press Enter. `cook` makes one new folder and opens the tool's own login. When you are done, you are back in the list.

| Tool | New folder | How it stays apart |
| --- | --- | --- |
| Claude Code | `~/.claude-NAME` | `CLAUDE_CONFIG_DIR` |
| Codex | `~/.codex-NAME` | `CODEX_HOME`, with the login kept in that folder |
| Antigravity | `~/.gemini-NAME` | `--gemini_dir`, with the login kept in that folder |
| Colab | `~/.colab-NAME` | `--auth adc` and `--config`, with `CLOUDSDK_CONFIG` |

A new folder starts without your settings, skills and history. `cook name codex main work` changes what an account is called in the list. Delete hides an account that is signed out, and leaves its folder as it is.

## Your other logins

A new account never uses a folder that is already there, and `cook` never signs anything out.

Antigravity needs more care, because it keeps one login in the keychain for every folder. `cook` starts an added account with `AGY_CLI_FORCE_FILE_TOKEN_STORAGE`, which Google does not document and may change. On macOS the login also runs in a sandbox that can't reach the keychain, so if the setting ever stops working, the new login fails and the old one stays. On Linux and Windows there is only the setting. After each login `cook` checks that your main account is still the same person.

The [Colab CLI](https://github.com/googlecolab/google-colab-cli) keeps one login too. An added Colab account doesn't touch it: it signs in with `gcloud auth application-default login`, the second way Google documents for that CLI, into its own folder. You need the Google Cloud CLI for that, and only for that.

## Colab

The `colab` tab is there when the Colab CLI is installed. It is not part of `all`, because units don't run out at the end of the week.

Colab is for your agents, so there is nothing to start here. Enter picks the account they use and copies a line you can paste to one. From then on `cook colab` is the Colab CLI on that account, with every command it has:

```sh
cook colab run train.py
```

`run` and `new` rent the GPU you chose with Shift+Tab on the `colab` tab, unless the command names one itself. Under the list `cook` says how long the units of the chosen account last on that GPU, and what your agents did with it: each run of the last 30 days with its GPU, its time and its units, the running one first. A machine that is on and does nothing is called out on top. An account without runs shows what an hour, a night and a day on that GPU cost.

The runs come from the history the Colab CLI keeps in `~/.config/colab-cli/history`. `cook` takes the name, the times, the GPU and the way a run ended, and never your code or its output. That history doesn't name the account, so `cook` gives each `run` and `new` a name, like `train-4f2a`, unless the command has one, and notes the account next to it. A run it didn't start counts for the login the CLI itself has.

Google publishes no rates, so a rate with `~` is what other people measured at the end of 2026. Once you had one machine on, its real rate takes that place.

`cook --skill` is the page an agent reads first. It tells the agent to stop what it started, and to stop and ask when the units are gone. Delete, twice, stops a machine that was left on. `cook` can't see if a machine is busy, so it only says what is on.

[Colab](https://research.google.com/colaboratory/faq.html) forbids several accounts to get around its limits. There is one picked account at a time and only you change it, on this screen. `cook` never spreads a job over two and never moves on when one is empty. Whether you may have a second account at all is between you and Google.

## The rules of the tools

- `cook` starts the tool you installed, unchanged. You sign in on the tool's own page.
- It never opens, copies or sends a login, and it calls no private address of Anthropic, OpenAI or Google.
- You choose each account yourself. It never moves work to another account when one is empty.
- It is for your own accounts. Sharing or reselling a plan is against the rules of [Anthropic](https://code.claude.com/docs/en/legal-and-compliance) and [Google](https://antigravity.google/terms).

None of these pages says how many plans one person may have. Anthropic writes that its limits assume ordinary, individual use, so read them before you add a lot of accounts.

## When something is wrong

`cook doctor` checks each tool, each account and the variables that take over a login, and exits with 1 if there is something to fix. It prints no email and no key, so you can paste it into an issue.
