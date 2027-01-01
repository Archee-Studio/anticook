# More than one account

Choose **new account** at the end of the list, pick the tool with the left and right arrows, type a name and press Enter. `cook` makes one new folder and opens the tool's own login. When you are done, you are back in the list.

| Tool | New folder | How it stays apart | Where that comes from |
| --- | --- | --- | --- |
| Claude Code | `~/.claude-NAME` | `CLAUDE_CONFIG_DIR` | [Anthropic](https://code.claude.com/docs/en/authentication): "give each account its own configuration directory" |
| Codex | `~/.codex-NAME` | `CODEX_HOME`, and `cli_auth_credentials_store = "file"` in its `config.toml` | OpenAI documents [the folder](https://learn.chatgpt.com/docs/config-file/environment-variables) and [the setting](https://learn.chatgpt.com/docs/auth) |
| Antigravity | `~/.gemini-NAME` | `--gemini_dir`, and a login kept in that folder | our own way, see below |
| Colab | `~/.colab-NAME` | `--auth adc` and `--config`, with `CLOUDSDK_CONFIG` | Google documents [the two flags](https://github.com/googlecolab/google-colab-cli) and [the folder](https://docs.cloud.google.com/sdk/docs/configurations) |

`cook name codex main work` changes what an account is called in the list. Delete hides an account, and leaves its folder and its login as they are. Add the same name again to bring it back.

If your account folders already share their skills and history through one folder, a new one is linked to it too. If not, it uses the ones of your main account. The login is never shared. Links to skills are documented for [Claude Code](https://code.claude.com/docs/en/skills) and [Codex](https://learn.chatgpt.com/docs/build-skills). Links to history are our own way, and neither company writes about them.

## Your other logins

A new account never uses a folder that is already there, and `cook` never signs anything out.

**Claude Code** keeps a login in the macOS keychain, one entry for each folder, and [in a file](https://code.claude.com/docs/en/authentication) on Linux and Windows.

**Codex** keeps an added login in `auth.json` in its folder. OpenAI says to [treat that file like a password](https://learn.chatgpt.com/docs/auth). `cook doctor` tells you when other people can read it or when it is inside a git repository.

**Antigravity** needs more care, because it keeps [one login in the keychain](https://antigravity.google/docs/cli/hub) for every folder and for its app. `cook` starts an added account with `AGY_CLI_FORCE_FILE_TOKEN_STORAGE`, which Google does not document and may change. `--gemini_dir` is only in the help of `agy acp`. On macOS the login and the questions about quota also run in a sandbox that can't reach the keychain, so if the setting ever stops working, the new login fails and the old one stays. When you open the account to work, and on Linux and Windows, there is only the setting. After each login `cook` checks that your main account is still the same person. An added account also carries `COOK_INSIDE_AGY`, so a `cook` started by its agent drops the setting again before it asks your main account.

**Colab** keeps one login too. An added account doesn't touch it: it signs in with [`gcloud auth application-default login`](https://docs.cloud.google.com/sdk/gcloud/reference/auth/application-default/login), the second way the [Colab CLI](https://github.com/googlecolab/google-colab-cli) documents, into its own folder. You need the Google Cloud CLI for that, and only for that.

**The desktop apps** of Claude and ChatGPT have their own sign-in, so look at the name in their corner. The Antigravity app shares the login of your main account.

## What the companies allow

We read these pages on 1 January 2027. They change, and this is not legal advice.

| Question | Anthropic | OpenAI | Google |
| --- | --- | --- | --- |
| May another program start the tool? | Yes, for the [unmodified Claude Code](https://code.claude.com/docs/en/legal-and-compliance) you sign in to yourself | It doesn't say. It documents [`codex app-server`](https://learn.chatgpt.com/docs/app-server) for other programs | Yes: the [terms](https://antigravity.google/terms) permit "running the unmodified Antigravity harness". The Colab CLI is [made for agents](https://github.com/googlecolab/google-colab-cli) |
| May it use the login itself? | [No](https://code.claude.com/docs/en/legal-and-compliance) | [Never share the files that hold it](https://help.openai.com/en/articles/20001542) | [No](https://antigravity.google/terms) |
| May you have several accounts? | It gives no number, and its limits assume "[ordinary, individual usage](https://code.claude.com/docs/en/legal-and-compliance)" | [Yes](https://help.openai.com/en/articles/20001068), each with its own plan | It gives no number |
| May you use them to get around a limit? | Not around its [safeguards](https://www.anthropic.com/legal/aup). It doesn't say if a usage limit is one | [No](https://openai.com/policies/terms-of-use/). It doesn't say if changing to your own second plan counts | Colab: [no](https://research.google.com/colaboratory/faq.html), on every runtime it manages |
| May you share or sell an account? | [No](https://www.anthropic.com/legal/consumer-terms) | [No](https://openai.com/policies/terms-of-use/) | No, for [Antigravity](https://antigravity.google/terms) and for [Colab](https://research.google.com/colaboratory/tos_v6.html) |

So this is what `cook` does:

- It starts the tool you installed, unchanged. You sign in on the tool's own page.
- It never opens, copies or sends a login, and it calls no private address of Anthropic, OpenAI or Google.
- You choose each account yourself. It never moves work to another account when one is empty.
- It is for your own accounts.
- Yolo is off until you turn it on. [Anthropic](https://code.claude.com/docs/en/permission-modes) says to use it only in a place cut off from the rest, and [OpenAI](https://learn.chatgpt.com/docs/agent-approvals-security) doesn't recommend it.

Where a page says nothing, we can't say yes for the company. Read it before you add a lot of accounts.

## Colab

The `colab` tab is there when the Colab CLI is installed. It is not part of `all`, because Colab counts units and not a week.

Colab is for your agents, so there is nothing to start here. Enter picks the account they use, and Enter again copies a line you can paste to one. From then on `cook colab` is the Colab CLI on that account, with every command it has:

```sh
cook colab run train.py
```

`run` and `new` rent the GPU you chose with Shift+Tab on the `colab` tab, unless the command names one itself. An agent may do that for one run, and your choice stays. The list says how long the units of each account last on that GPU. Under it is what your agents used in the last 90 days: a line of dots, bigger where they used more, then each run with its GPU, its units, how long it took and its date, the running one first. The bar of a run is full at 24 hours. A machine that is on and does nothing is called out on top. An account without runs shows what an hour, a night and a day on that GPU cost.

The runs come from the history the Colab CLI keeps in `~/.config/colab-cli/history`. `cook` takes the name, the times, the GPU and the way a run ended, and never your code or its output. That history doesn't name the account, so `cook` gives each `run` and `new` a name, like `train-4f2a`, unless the command has one, and notes the account next to it. A run it didn't start counts for the login the CLI itself has.

We found no page of Google with the units each GPU costs, so a rate with `~` is what other people measured at the end of 2026. Once you had one machine on, its real rate takes that place.

`cook --skill` is the page an agent reads first. It tells the agent to stop what it started, and to stop and ask when the units are gone. Delete, twice, stops every machine that was left on for that account.

[Colab](https://research.google.com/colaboratory/faq.html) forbids "using multiple accounts to work around access or resource usage restrictions". There is one picked account at a time and only you change it, on this screen. `cook` never spreads a job over two and never moves on when one is empty. Don't do it by hand either. Without paid units, Colab also forbids SSH shells, remote desktops and a few other uses on that page.

## When something is wrong

`cook doctor` checks each tool, each account and the variables that take over a login, and exits with 1 if there is something to fix. It prints no email and no key, so you can paste it into an issue.
