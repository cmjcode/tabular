# ADR 0030: Git credential prompts through Tabular (askpass)

Status: accepted (2026-12-19)

## Context

Tabular runs the `git` CLI with `GIT_TERMINAL_PROMPT=0` and `GCM_INTERACTIVE=never`, so a
fetch, pull, push or clone that needs a password, a key passphrase or an SSH host-key
answer used to fail with an error that told the user to go to a terminal. Git and OpenSSH
both support an askpass program: git calls `GIT_ASKPASS` (even with terminal prompts off)
and ssh calls `SSH_ASKPASS` when `SSH_ASKPASS_REQUIRE=force`. The program prints the answer
on stdout.

## Decision

- The askpass program is the `tabular` executable itself. When `TABULAR_ASKPASS` is set,
  `tabular <prompt>` acts as the askpass client before anything else in the CLI dispatch
  (`agent/cli.rs`), prints the answer and exits; a cancelled or timed-out prompt exits
  non-zero, so git fails as it would without an answer.
- Transport: for each network operation the UI opens an `AskpassSession`
  (`src/git/askpass.rs`): a TCP listener on `127.0.0.1` with a port picked by the OS and a
  256-bit random token. The plan proposed answer files in a private folder; a socket was
  chosen instead because the answer then never touches the disk, and it works the same on
  macOS, Linux and Windows. The client refuses any non-loopback address.
- Environment set on the git child only: `GIT_ASKPASS`, `SSH_ASKPASS`,
  `SSH_ASKPASS_REQUIRE=force`, `TABULAR_ASKPASS` (address), `TABULAR_ASKPASS_TOKEN`, and
  `DISPLAY=:0` on Unix when unset (older OpenSSH ignores `SSH_ASKPASS` without it).
- Protocol: the client sends `token\n` and the prompt, then closes its write side. The
  session compares the token in constant time, classifies the prompt (username, password,
  passphrase, host key, other) and hands it to the UI. The answer goes back on the same
  stream; the cancel marker `\x18` or an empty reply means cancel. The client waits at most
  120 s.
- Only operations the user starts (Fetch, Pull, Push, Clone, and the network actions in Git
  Graph) get a session. Background git calls never prompt (they keep the terminal-prompt-off
  behaviour). Preferences > Git > "Ask for credentials in Tabular" turns the dialog off.
- Answers are never stored by Tabular: not in settings, secrets, logs, history, errors, the
  AI context or Engram. The input buffer and the answer are zeroized after use. Git's own
  credential helper may still remember a password after a successful operation, which the
  dialog says. No password is passed in argv: git passes only the prompt text as the
  argument.
- Every network git child runs in its own process group (Unix) and is registered while it
  runs. Cancel and timeout kill the whole group (Windows: `taskkill /T /F`), so ssh and
  credential helpers end too; `shutdown_network()` kills any that are left when Tabular
  quits.
- Progress: network commands get `--progress`; stderr is read in chunks and split on `\r`
  and `\n`, and lines such as `Receiving objects: 42% (420/1000)` become a progress bar.

## Threat model

A process running as the same user can read git's environment (and so the address and
token) while the operation runs, and could connect first and receive the answer. That is
the same exposure as git's own credential cache socket and an SSH agent. Other users cannot
read the environment, and the listener only accepts loopback connections with the token.
Each operation has its own session and token, so two repositories asking at the same time
cannot receive each other's answers.

## Consequences

- No credential storage in Tabular; the OS keychain via the git credential helper stays the
  single place a password is kept.
- GPG/SSH commit-signing passphrases (pinentry) are out of scope.
