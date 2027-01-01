# Git client

The **Git** tab in the sidebar is a small git client for the code that goes with your
databases and APIs, plus **Merge Review** for GitHub pull requests and GitLab merge
requests with an AI review.

It uses the `git` installed on your computer. If git is missing, Preferences > Git says
so and the local features stay disabled.

## Repositories

The repository list is shared with the rest of Tabular. A repository shows up when:

- a diagram group has a repository (group menu > Repository),
- an HTTP API folder has a repository,
- a project has a repository URL, or
- you add it in the Git tab with **+ > Add local folder…**, **Clone repository…** or
  **Init repository…**.

**+ > Add folder & set up everything…** also creates the repository's project, database
connections, API folders and diagram, and keeps them in sync with git. See
[REPO_SETUP.md](REPO_SETUP.md).

Entries that point to the same repository are merged by their git URL, so
`git@github.com:org/app.git` and `https://github.com/org/app` are one repository. The
line under a repository tells you which diagram groups, API folders and projects use it.

### One section per repository

Like Source Control in VS Code, the sidebar shows every repository of the project
selected in the project switcher at once. Each repository is a section you can open
and close. Its header shows the current branch, commits behind/ahead, the number of
changes, and buttons for **Git Graph** and **Fetch**. Right-click the header for
Pull, Push, Reveal in file manager, Copy path, and Remove from list.

An open section has its own **Changes / Branches / History / Review / Files** buttons,
and remembers which one you used. **Files** lists the repository's tracked files plus new
files that are not ignored, as a folder tree with a name search; clicking a file opens it
in the File Viewer (see `docs/FILE_VIEWER.md`). Operations run per repository, so a fetch in one
repository does not block a commit in another.

A repository belongs to a project when the project's repository URL points to it, when
a diagram group of the project's connections or an HTTP API folder of its workspace
uses it, or when you added it with **+** while that project was selected. Other
repositories are listed under **Other repositories**; right-click one and choose
**Add to project** to move it. With no project selected, every repository is listed.
The **Fetch all** button in the sidebar header fetches every repository of the project.

If a repository is known only by its URL (for example a teammate set it on a diagram
group), the Git tab offers **Clone…** or **Choose folder…**. The folder you pick or
clone into is also saved for those diagram groups and API folders on this computer.
When a repository already has a folder but some linked items do not, use **Use this
folder**.

Folders are personal to this computer and are not synced. Repositories you add in the
Git tab and the Git settings are stored in `git_repos.json` in the Tabular data folder.

## Changes

- Click a file to see its diff in the editor area, side by side or unified.
- Diffs show syntax colours for the file's language and mark the words that changed
  inside a changed line. Turn either off in **Preferences > Git > Diffs** ("Syntax
  highlighting in diffs", "Highlight changed words") or with the commands **Git: Toggle
  Syntax Highlighting in Diffs** and **Git: Toggle Changed-Word Highlighting**. Lines
  longer than 2,000 bytes (minified files) stay plain.
- A changed image (PNG, JPEG, GIF, WebP, BMP, ...) shows **Before** and **After** side by
  side with size and dimensions, or as an **Onion skin** with a slider from old to new.
  An added or deleted image shows "Added" or "Deleted" on the missing side; images over
  20 MB show "Image too large to preview". SVG files show as a text diff. Merge Review
  still shows "Binary file" for images.
- **+** stages a file, **−** unstages it. Right-click a file or a section header for
  more: stage all, unstage all, discard changes, copy path.
- Write a message and click **Commit** (or press Ctrl/Cmd+Enter). With nothing staged,
  the button says **Commit all** and commits every change, like VS Code.
- **Amend** rewrites the last commit. Leave the message empty to keep the old one.
- The ✨ button asks your AI backend to write the commit message from the diff.

Discarding changes and removing untracked files always asks for confirmation.

### Stage, unstage or discard part of a file

In a file diff, each hunk header has its own buttons: **Stage hunk** and **Discard hunk**
in a working tree diff, **Unstage hunk** in a staged diff. To pick single lines, click a
changed line (in side-by-side mode, click the left side for a removed line and the right
side for an added line). Shift-click selects a range from the last clicked line,
Cmd-click (Ctrl-click on Windows and Linux) adds or removes one line. A toolbar above the
diff then offers **Stage selected lines**, **Unstage selected lines** or **Discard selected
lines…**, and **Clear selection** (or press Esc). The same actions are in the command
palette and under Tools: **Git: Stage Selected Lines**, **Git: Unstage Selected Lines**,
**Git: Discard Selected Lines**.

Tabular builds a patch from the selection and applies it with `git apply`. Before it does,
it reads the diff again; if the file changed since the diff was shown, nothing is applied
and the diff reloads. Discarding lines asks for confirmation and cannot be undone. Windows
line endings and files without a final newline are kept as they are. When a picked line
sits after a last line that has no trailing newline, the change that adds that newline is
included too, so the file never ends up with two lines joined. Picking lines never stages
or reverts a file mode change (chmod); stage the whole file for that.

Some diffs can only be staged as a whole: binary files, renamed files in Staged Changes,
untracked files (stage the new file first, then pick lines in Staged Changes), a file
replaced by a symlink (or the other way round) and files that are not UTF-8 text. The diff says which case applies.

### Stashes

The **Stashes** list sits under the changes (also when the working tree is clean).
**Stash changes…** opens a dialog with an optional message and three choices: **All
changes** (optionally with untracked files), **Only staged changes** (needs git 2.35 or
newer) and **Selected files**. Right-click a file for **Stash this file…**, or a section
header for **Stash staged changes…** / **Stash all changes…**; the same dialog opens with
that choice made. Right-click a stash to **Open** it (its message and changed files, like a
commit), **Apply**, **Apply and restore index**, **Pop**, **Create branch…** (the stash is
applied on the new branch and dropped) or **Drop…**. **Drop…** and **Drop all stashes…**
ask first and cannot be undone. Also in the Tools menu and the command palette: **Git:
Stash Changes…** and **Git: Stash Staged Changes…**.

## Branches and history

- **Branches**: create a branch from HEAD, double-click a branch to check it out (a
  remote branch becomes a local tracking branch), right-click to remove it.
- **History**: the latest 200 commits of the current branch with a small graph, and
  **Load more**. Click a commit to see its message and changed files, or click
  **Open Git Graph** for all branches.
- Pull only fast-forwards unless you turn on **Pull with rebase** in Preferences > Git.
  Push sets the upstream on the first push of a new branch.
- When a merge, rebase, cherry-pick or revert stops on conflicts, the section and Git
  Graph show **Continue** and **Abort**.

When Fetch, Pull, Push or Clone (and the network actions in Git Graph) need a
username, password, SSH key passphrase or a yes/no answer for an unknown SSH host,
Tabular shows a sign-in dialog. Tabular passes your answer to git only and never saves
it; your git credential helper may remember a password after a successful sign-in.
Cancel in the dialog stops the operation ("Sign-in was cancelled"). An unanswered
prompt gives up after two minutes. Git calls that Tabular runs in the background never
ask. Turn the dialog off in **Preferences > Git > Ask for credentials in Tabular**; then
these operations fail with a hint to set up credentials in a terminal.

While a network operation runs, the repository section shows git's progress (for
example "Receiving objects 42%") with a cancel button. **Git: Cancel Network
Operation** (Tools menu, command palette) stops every running fetch, pull, push and
clone, including the ssh and credential-helper processes git started. Quitting
Tabular stops them too.

### Reflog

Switch the History section from **Commits** to **Reflog** (or run **Git: Show Reflog**)
to see where HEAD has been: checkouts, commits, resets, rebases, with the newest first and
**Load more** after 200 entries. Double-click an entry to open its commit. Right-click for
**Create branch here…**, **Checkout (detached)**, **Reset current branch here…** and
**Copy hash**. A hard reset discards uncommitted changes and asks for confirmation; a soft
or mixed reset keeps them. The reflog is a quick way to find a commit lost after a reset or
a rebase.

### Worktrees

The Branches section lists the repository's worktrees: the main folder plus each linked
worktree with its branch (or detached commit), and a mark when one is locked or its folder
is gone. **Add worktree…** (also **Git: Add Worktree…**) checks out a new branch, an
existing branch or a detached commit in a second folder; the suggested folder is next to
the repository, named `<repository>-<branch>`. The folder must not exist yet or be empty,
and a branch can be checked out in only one worktree at a time. Right-click a worktree for
**Open as repository**, **Reveal in file manager**, **Copy path**, **Remove…** and **Force
remove (discard changes)…**; both remove actions ask first. **Prune** forgets worktrees
whose folder was deleted. A worktree opened as a repository has the same remote URL, so it
does not get a separate sidebar entry when the repository list is merged by URL; open it
with **Open as repository**.

### Submodules

When a repository has submodules, the Branches section lists them with their commit and
state (up to date, not initialized, modified, conflict). Right-click for **Initialize and
update**, **Update**, **Sync URLs**, **Open as repository**, **Reveal in file manager** and
**Deinitialize…** (asks first; it removes the submodule's checked-out files, not its entry
in `.gitmodules`). **Git: Update Submodules** initializes and updates every submodule;
like Fetch it can ask for credentials and shows progress with a cancel button. In Changes,
a submodule gets a "submodule" badge, and its diff shows the old and new commit with
**Open as repository**.

### Resolving conflicts

Click a file under **Merge Conflicts** to open it in the conflict editor (right-click >
**Open in diff view** shows the raw diff instead). Each conflict block shows both sides
next to each other, plus the common base when your `merge.conflictStyle` is `diff3` or
`zdiff3`. Longer markers (`conflict-marker-size`, or the 8-character markers git writes
for rename conflicts) are read too.

The columns and buttons name the sides for the operation that stopped: during a merge
**Current branch** and **Incoming branch**; during a rebase **Upstream (rebasing onto)**
and **Your commit**; during a cherry-pick **Picked commit**; during a revert **Before the
reverted commit**. For each block choose **Accept** for one side, **Accept both**, both
in the other order, or **Edit** to write the result yourself. The arrows in the header
jump between blocks. When every block is resolved, **Save and mark resolved** writes the
file and stages it, then the next conflicted file opens. Line endings follow the file
(CRLF stays CRLF), and a file that had no final newline keeps it that way.

**More > Replace with …** takes one side for the whole file. Binary files offer the same
choice; a file deleted on one side offers **Keep file** and **Delete file…**, and a file
that is no longer in the working tree (deleted on both sides, or by hand) offers
**Delete file…**. Saving is refused when the file changed on disk after it was opened,
when another git operation is running in the repository, or when the file is no longer
in conflict (the view reloads). If a side contains a line that looks like a conflict
marker, or a marker cannot be read, the editor sends you to **Open in diff view** instead
of guessing. Closing a conflict tab, closing other tabs or quitting with unsaved choices
asks first.

When no conflicts are left, the sidebar and the conflict tab show **Continue merge** (or
rebase, cherry-pick, revert). The command **Git: Open Next Conflict** opens the first
conflicted file of the current repository.

### Interactive rebase

Right-click a commit in Git Graph (or in the sidebar **History**) and choose
**Interactive Rebase from Here…**, or run **Git: Interactive Rebase…** to rebase the
commits that are not on the upstream yet. A tab lists the commits after the chosen one,
oldest at the top. Drag a row by its handle (or use the arrows) to reorder, and pick an
action per commit:

- **Pick** keeps the commit, **Drop** removes it.
- **Reword** keeps the changes and opens the message for editing.
- **Squash** and **Fixup** join the commit into the one above it. The last commit of a
  squash group has an optional **Combined message**; left empty, git combines the
  messages (Squash) or keeps the first one (Fixup).

**Start rebase** stays disabled while the plan cannot run (for example the first commit
is a squash, or a reworded message is empty) or changes nothing. The confirmation says
how many commits are rewritten, how many are dropped, and how many are already on the
upstream (those need a force push afterwards); it turns red when commits are dropped or
already pushed. Local changes are stashed and put back afterwards (`--autostash`); if
they conflict when they come back, Tabular warns you and the stash keeps them.

Tabular hands git a prepared todo list, so no editor opens. New messages are written to
files in the repository's git folder and applied with `git commit --amend -F <file>`, so
quotes, `$`, backticks and non-ASCII text arrive exactly as typed. These amends run with
`--no-verify`: commit hooks run for the original commits but not for the message change.
When a commit stops on a conflict, the conflict editor opens; resolve it and use
**Continue** or **Abort** as for any rebase. A range that contains merge commits is
refused, because a flat list cannot show them (`--rebase-merges` is not supported).

## Blame and file history

**Blame** shows who last changed each line of a file, when, and in which commit. Open a
tracked file in the File Viewer (for example from the **Files** list) and click the
person icon in its header, or run **Git: Toggle Blame**. Each block of lines starts with
the short hash, the author and the age; the coloured stripe is stronger for newer changes.
Hover a line for the full summary, author email and date; click it to open the commit.
Lines you have not committed yet show "Not committed yet". Blame is read-only: it is only
available while the file has no unsaved changes, and it turns off as soon as you edit the
text. Commits listed in `.git-blame-ignore-revs` at the repository root are skipped. The
button is disabled with the reason for files outside a repository or not committed yet.

**File History** lists every commit that changed a file, newest first, and follows
renames (`git log --follow`). Pick a revision to see its diff against the parent, with
the path the file had then; **Open commit** opens the whole commit. Open it from the
history icon in the File Viewer header, **Git: File History of Current File**, the
right-click menu of a file in **Files** or in the change lists, or of a file in the Git
Graph commit details. In **Files**, **Open with Blame** opens a file with blame on.

## Git Graph

**Git Graph** opens a repository's history in the editor area, modeled on the Git Graph
extension for VS Code:

- A colored graph of all local branches, remote branches, tags and stashes, with an
  **Uncommitted Changes** row on top. Branches that also exist on a remote show as one
  label (`main | origin`). Columns: Description, Date, Author, Commit. Drag a column
  edge to resize it.
- **Branches** filters the graph to the branches you tick; **Show Remote Branches**
  hides or shows remote branches. More commits load while you scroll.
- Click a commit for its details at the bottom: hash, parents (click to jump), author,
  committer, signature, labels, and the full message with Markdown, emoji shortcodes
  and issue links. The file list (list or tree) shows added/removed lines; click a file
  for its diff, double-click to open it in a tab.
- Ctrl/Cmd+click a second commit to compare the two. **Compare with Working Tree** is
  in the commit menu.
- **Start Code Review** marks every file you open as reviewed for that commit or
  comparison, so you can see what is left. The marks are kept between sessions.
- Find (Ctrl/Cmd+F) searches messages, hashes, authors and branch names, with match
  case and regular expression options. Ctrl/Cmd+R refreshes, Ctrl/Cmd+H jumps to HEAD,
  and the arrow keys move between commits while the details are open.
- **Remotes** (toolbar) adds, edits, renames, fetches, prunes and removes remotes.

Right-click for actions:

| Where | Actions |
|---|---|
| Commit | Add Tag, Create Branch, Checkout, Cherry Pick, Revert, Drop, Merge into current branch, Rebase current branch on this commit, Interactive Rebase from Here, Reset current branch to this commit (soft, mixed, hard), Compare, Copy hash or subject, Create Archive |
| Local branch | Checkout, Rename, Delete (optionally on the remote too), Merge, Rebase, Push (normal, force with lease, force), Create Pull Request, Create Archive, Select in filter, Copy name |
| Remote branch | Checkout as a local tracking branch, Delete on remote, Fetch into a local branch, Merge, Pull into current branch, Create Pull Request |
| Tag | View details, Delete (optionally on the remote too), Push, Create Archive |
| Stash | Apply, Pop, Drop, Create Branch from stash |
| Uncommitted Changes | Stash, Reset (mixed or hard), Clean untracked files |

Double-click a branch label to check it out. Every action that can lose work asks
for confirmation first, with a red button.

Graph settings are in the toolbar (ordering by commit date, author date or topology;
rounded or angular lines; date format; columns; tags, stashes, uncommitted changes,
first-parent only, reflog commits, muted merge commits) and in Preferences > Git
(author avatars, commits per page, commit signatures, prune on fetch, issue links).

## Merge Review

1. Open **Preferences > Git** and paste a token:
   - GitHub: a classic token with the `repo` scope, or a fine-grained token with
     *Pull requests: read & write*, *Commit statuses: read* and *Checks: read* (the last
     two show CI status).
   - GitLab: a personal access token with the `api` scope. Change **GitLab URL** for a
     self-hosted instance.

   Tokens are stored in the OS keychain.
2. Open a repository section and choose **Review**. **This repository** lists the
   requests of that repository. **Assigned to me** lists open requests where you are a
   requested reviewer, an assignee or the author. It starts with only the repositories
   listed in the Git sidebar; the filter icon in the list header (or Preferences > Git)
   shows every request. **View > Merge Requests Assigned to Me** opens that list from
   anywhere.
3. Click a request to open it in the editor area: changed files, side-by-side diff,
   description, labels and reviewers. **Search files & content…** filters the files by
   name or by text in their diff and highlights the matches. Drag the dividers to resize
   the file list, the two sides of the diff, the AI panel and the comment box;
   double-click a divider to reset it. The button in the AI panel's header moves the panel
   to the bottom or to the right.
4. **Review checks** run as soon as the files are loaded. The card above the diff shows:
   - **Merge**: whether the request merges cleanly into its target, the conflicting
     files, and how many commits it is ahead and behind. Tabular fetches the request into
     your local clone of the repository (a ref under `refs/tabular/review/`; nothing is
     pushed). Without a local clone this row says so.
   - **Schema**: tables and columns created, dropped, renamed or altered by SQL
     migrations and by Rails, Alembic, Knex and TypeORM migrations. Dropped and renamed
     objects are marked as breaking.
   - **SQL**: statements found in `.sql` files and in string literals of changed code,
     checked against the cached schema of the active project's connections (unknown
     tables and columns, syntax, style).
   - **Tables**: known tables that the change touches, with the connection they belong to.
   - **API**: routes added, removed or changed, and the saved HTTP requests that call
     them.
   - **Tests**: integration test suites and business flows that cover those routes.
     **Open** opens a suite.
   - Warnings for conflicts, a branch far behind its target, breaking schema changes,
     removed routes still used by tests, and SQL errors.

   **Refresh checks** runs them again. **Check out branch** checks out the request's head
   as branch `review/<number>` in your local clone.
5. **Analyze with AI** reviews every changed file and ends with APPROVE, APPROVE WITH
   SUGGESTIONS or REQUEST CHANGES, with sections for database impact, API impact and
   tests to run. Pick the backend in the AI panel or in Preferences > Git (*Backend for
   merge reviews*): an API key, or a CLI agent such as Claude Code, Antigravity or Gemini
   CLI. Claude Code and Gemini CLI can also read the request's code: Tabular checks it out
   at the request's head in a temporary folder (`tabular-review-worktrees` in the system
   temp folder), removes agent instruction and configuration files from it (`CLAUDE.md`,
   `AGENTS.md`, `GEMINI.md`, `.claude/`, `.gemini/`, `.mcp.json`, …), and runs the agent
   there with read-only tools only (Claude Code: Read, Grep and Glob; Gemini CLI: plan
   mode). The checkout is removed when the review ends, is cancelled or its tab is
   closed; leftovers from a crash are removed at the next start. Antigravity and custom
   CLI agents run without such limits, so they, like the API backend, get only the diff
   and Tabular's checks. The **Analyze** button waits until Tabular's checks finish. The
   language is set in Preferences > Git.

   If the backend fails before it has written anything (for example a quota error), the
   review goes on with the next backend you have enabled, and the panel says so. A review
   that started on a local provider never moves to another one, so the code stays on your
   computer.
6. Comment (Markdown, with preview, format buttons, and Cmd+Enter or Ctrl+Enter to post),
   use the AI review as a comment, **Merge** (merge
   commit, squash, or rebase on GitHub) or **Close**. Merge and close ask for
   confirmation. Draft requests cannot be merged.
7. **Approve** or **Request changes** submits your review on GitHub or GitLab, with the
   comment as its text. Request changes needs a comment with your reasons. GitLab has no
   "request changes" state: Tabular removes your approval, if any, and posts the comment
   starting with **Changes requested**. Draft requests cannot be approved. Both ask for
   confirmation.

The list refreshes every 5 minutes by default; change it or turn it off in
Preferences > Git.

### Merge or close several requests

Cmd/Ctrl-click adds a request to the selection, Shift-click selects a range. Right-click
the selection, or open the menu in the list header, to merge or close all of them.
Right-click a repository in the list for every open request in it. The same actions are in
the command palette as **Git: Merge Selected Merge Requests…** and **Git: Close Selected
Merge Requests…**.

The confirmation lists every request. They run one after another, each with a merge commit
and without deleting the source branch. Draft requests are skipped and reported. **Cancel**
finishes the current request and then stops. At the end Tabular shows how many succeeded
and why the others failed.

### Merge & Fix/Repair

**Merge & Fix/Repair** merges the request, pulls its target branch and lets Claude Code fix
the findings of the AI review. Run **Analyze with AI** first.

1. Tabular checks the clone and Claude Code before it changes anything: the folder must be a
   clone of the request's repository, without uncommitted changes and not in the middle of a
   merge or rebase.
2. You confirm. Tabular merges the request with the merge method chosen in the tab.
3. It checks out the target branch and pulls it with `--ff-only`.
4. Claude Code opens in the Terminal panel with the review as its task. It runs
   interactively with its normal permission prompts, and is told not to commit or push: you
   review the changes and commit them.

The merge cannot be undone from here. If a later step fails, the message says that the
request is merged and which step did not run.

Where it runs:

| | Merge & Fix/Repair runs | Terminal panel |
|---|---|---|
| macOS, Windows, Linux | In your local clone, or on a repair host | Local shells and SSH sessions |
| iPad, iPhone, Android | On a repair host | SSH sessions |
| Mac App Store version | On a repair host | SSH sessions, and local shells limited by the App Sandbox |

#### Repair host

A repair host is another machine, reached over SSH, that has a clone of the repository. Set
it up once per repository with the server icon next to **Merge & Fix/Repair**, or with
**Git: Repair Host…**:

- **SSH profile**: a profile from Database > SSH & Credential Profiles. On iPad, add
  the private key there with **Choose File…** or **Paste**.
- **Folder on the host**: the clone, for example `~/code/my-app`.
- **Claude Code**: `claude`, or its full path on the host.
- **Use this host although the repository is also on this computer**: without it, a desktop
  uses the local clone when there is one.

**Test** connects and checks the folder, its remote and Claude Code. On the host you need:

- a clone of the repository in which `git pull` works without asking for a password,
- Claude Code, installed and signed in,
- `tmux` (recommended). With it Claude keeps working when the connection drops, which
  happens on iPad when Tabular goes to the background; **Reconnect** returns to the same
  session. Without it, the session ends with the connection.

### Create a pull request

**Git: Create Pull Request…** (Tools menu or command palette), **Create Pull Request…** in
a repository's context menu, or **Create Pull Request** on a branch in the Git Graph opens
a dialog for the current branch:

- The target starts at the repository's default branch on GitHub or GitLab; pick another
  `origin/*` branch from the list.
- The title is the latest commit's subject. With more than one commit ahead of the target
  the description lists them (`- subject`). The description is Markdown, with a preview.
- **Create as draft** makes a draft pull request on GitHub; on GitLab the title gets the
  `Draft: ` prefix, which every supported GitLab version understands.
- A branch without an upstream shows **Push and create**: Tabular pushes it to `origin`
  (`git push -u`, with the same sign-in prompt and progress as **Push**) and then creates
  the request. If the branch has local commits that are not pushed, the dialog says how
  many.
- **Open in browser instead** opens the provider's "new pull request" page.

When the request is created it opens in a Merge Review tab and the repository's list
refreshes. A missing token shows the error with an **Open Preferences** button.

### Line comments

In a Merge Review tab, hover a line of the diff and click the comment icon in its gutter.
Removed lines are commented on the old side, added lines on the new side, unchanged lines
on both. Lines that already have comments show a comment icon with the count; click it to
read the thread and reply. Comments are Markdown, with a preview. Comments whose line no
longer exists in the latest commit are listed under **Outdated comments** below the diff.

If someone pushed to the request after the tab loaded, GitHub refuses the comment. Tabular
reloads the request and asks you to try again.

### CI status

The Merge Review header shows the checks of the request's latest commit: GitHub check runs
and commit statuses (up to 300 check runs), or the GitLab head pipeline and its jobs. The
badge sums them, failures first ("2 failing, 14 passed"). Click it for the list, a
**Details** link per check and **Refresh**. While checks are still pending or running and
the tab is visible, the status refreshes every 30 seconds; hidden tabs and closed tabs are
not refreshed. Re-running jobs is not available; **Details** opens the provider page.

### What is sent where

- Diffs sent to an AI API provider go through the same secret redaction as the rest of
  Tabular, and the AI Assistant switch in Preferences > Privacy blocks them.
- The first 40,000 characters of the diff go into the review prompt; later files are
  listed as not shown.
- Tabular's checks (merge status, schema changes, SQL findings, affected endpoints and
  tests) are added to the review prompt, redacted like the diff. Fetching the request
  into your clone only happens when *Fetch the request into the local clone* is on
  (Preferences > Git).
- Git and the GitHub/GitLab API are contacted only for actions you start, listed under
  Preferences > Privacy > Always initiated by you. The one automatic call is the CI
  status refresh of an open, visible Merge Review tab while its checks are running.
- Tokens are read from the OS keychain (Preferences > Git) and never appear in logs,
  error messages or AI prompts.
- When a review moves to the next backend after a failure, that backend gets the same diff
  and checks. Only backends you enabled are used.
- Merge & Fix/Repair gives Claude Code a file with the review, the request's title and
  branches, and the list of changed files. It is kept in the `git_repair` folder in the
  Tabular data folder, or in `~/.tabular/git_repair` on a repair host, readable only by you
  on macOS and Linux.
  Tokens are never sent to a repair host; git there uses the host's own sign-in.
- Author avatars are initials by default. If you choose **Gravatar** in Preferences >
  Git, an MD5 hash of each author's email is sent to gravatar.com; the images are
  cached in the `git_avatars` folder in the Tabular data folder.

## Not included yet

For repair hosts and SSH sessions: jump hosts, two-factor (keyboard-interactive) sign-in,
keys from ssh-agent, and port or agent forwarding.

AI reviews through an API key arrive in one piece instead of appearing word by word; CLI
agents do stream.

Suggested changes and multi-line comment ranges, CI status in branch and request lists,
re-running CI jobs, Bitbucket, blame of an older revision, line history (`git log -L`), the `edit` and `break` steps
and `--rebase-merges` in interactive rebase, syntax
highlighting inside conflict blocks, image diffs in
Merge Review and the Git Graph detail panel (open the file in a tab to see them),
resolving the conflicts of a merge request in Merge Review,
picking lines of an untracked file before it is staged, and editing a hunk by hand before
staging it.
