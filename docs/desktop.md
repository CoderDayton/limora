# Desktop window

How the GPUI window behaves: launching, spaces, tabs, panes, panels, images, zoom, keyboard shortcuts, settings, light and dark mode, agent status and plan usage.

- [Launching](#launching)
- [Run from login](#run-from-login)
- [Layout](#layout)
- [Spaces](#spaces)
- [Tabs](#tabs)
- [Panes](#panes)
- [Files and the status bar](#files-and-the-status-bar)
- [Images](#images)
- [Zoom and default size](#zoom-and-default-size)
- [Keyboard shortcuts](#keyboard-shortcuts)
- [Settings](#settings)
- [Light and dark mode](#light-and-dark-mode)
- [The terminal](#the-terminal)
- [Closing and reconnecting](#closing-and-reconnecting)
- [Coming back after a restart](#coming-back-after-a-restart)
- [Agent status](#agent-status)
- [Plan usage](#plan-usage)
- [Platform notes](#platform-notes)

## Launching

```sh
limora .
```

`limora FOLDER` saves the folder as a space and shows it: the session last used there if it still runs, else another one running in it, else a new `$SHELL`.

- The window remembers the open space and each space's last session. The launcher entry passes your home folder, which names no choice, so it reopens the space you last had open; any other folder opens as asked, on its own last session. A session that is gone starts a new shell. After a reboot, see [Coming back after a restart](#coming-back-after-a-restart). A window closed on a file or a diff reopens on that tab: a file with its caret on the same line and column and the same lines in view, a diff scrolled to the same row.
- There is one window per root. When one is open it takes the folder and comes forward; otherwise a window opens detached, so the terminal gets its prompt back.
- The root is `$XDG_DATA_HOME/limora` (else `~/.local/share/limora`, created mode 0700). A core starts there when none is running, and the window keeps its tabs, splits, panel sizes and position in `state.json`.
- `limora` takes only a folder. The core's commands live in `lc` (see the [CLI reference](cli.md)); a folder called `core` is just a folder.
- Running `limora FOLDER` starts `lc serve --root ROOT` when no core answers, using the `lc` beside `limora`, else the first on `PATH`.

## Run from login

The packages and `install.sh` add the launcher entry and the service. To keep the core running from login:

```sh
systemctl --user enable --now limora-core
```

The AppImage, the Flatpak and the Mac app have no service; the window starts the core.

From a source checkout on Linux, install both by hand:

```sh
cargo install --locked --path crates/limora-core --path .
mkdir -p ~/.config/systemd/user ~/.local/share/applications ~/.local/share/icons
cp assets/limora-core.service ~/.config/systemd/user/
systemctl --user enable --now limora-core
cp assets/limora.desktop ~/.local/share/applications/
cp -r assets/icons/hicolor ~/.local/share/icons/
```

The service stops only the core (`KillMode=process`), so shells keep running across restarts. The launcher opens your home folder. On a Mac, `packaging/macos.sh` builds the app and its `.dmg`. An icon for Windows (`.ico`) is in `assets/icons/`.

## Layout

The window is three cards (the sidebar, the terminal and Files) above a status bar fixed along the bottom edge. The terminal card holds the tabs on top. Drag the inner edge of the sidebar or Files to resize it; a double click there restores its default width. Saved screens have no cursor.

## Spaces

Spaces are folders saved in `ROOT/spaces.json`, listed in the order they were added until you move them, with a count of live sessions.

- The sidebar has three layouts, chosen under its options button or in **Settings → Sidebar & files → Layout**: **Cards** (the default) draws each space as a card, **Tree** as an outline whose sessions hang from their space by a rounded guide, and **Rail** as a column of space tiles beside the one space shown. Folding, the menus, dragging to reorder and the rows themselves work the same in all three; the rail has no folding. Clicking a rail tile shows its space and opens the session last used there. A tile carries a light for the first session that needs you, else for its first session with one, and names the space, its tab count and what needs you on hover; the `+` beside the shown space's name makes a worktree, the `+` under the tiles adds a space, and the rail's options button sits at the foot of the tiles.
- Each space's badge shows two letters: the initials of its first two words (`field-guide` is FG), else the first two letters of its name (`trailhead` is Tr). When a later space would get the same letters, its second letter moves along its name until the pair is free (`proj` then `project` gives Pr and Po), so adding a space never changes the badges already shown. An icon picked under Edit replaces the letters.
- A session belongs to the deepest space it started in. A running session started outside every space saves its git project (or folder) as a new space.
- Clicking a space's header folds or unfolds its card; the chevron beside it does the same. Its sessions are what open a terminal.
- The focused space opens as a card: its branch and the lines changed since the last commit, new unignored files included (`+443 −124`, or its folder outside git), and its sessions. `Ctrl+Shift+T` starts a new one there. A folded space is the same card at one line, with its count of running sessions and, while an agent works or needs you, a light in its colour; hovering it swaps the count for `⋯` and the chevron.
- Each session shows its program's icon (coding agents such as `claude` or `codex` and shells such as `zsh` or `fish`, a terminal for anything else, read from the program in front, so `claude` inside a shell counts), a state light, the folder it is in relative to its worktree (nothing at the worktree's root, so most rows are one line) and, on the right, how long it has run. A session in no tab is dimmed and shows a detach mark in place of its age; clicking it opens it in a new tab. A session's name or line, a space's name or the line under it, or a worktree's label cut off with `…` shows in full in a tooltip after the pointer rests on it for 0.7 seconds.
- Tooltips show after the pointer rests on a control for 0.45 seconds, and at once when it moves on to a neighbour. Each points at its control from the side with room, stays inside the window, wraps long text and shows the control's shortcut as set in Settings. A key press, a click or a scroll puts it away.
- Hovering a session shows `×` in place of its age, which ends it. Right-click a session for Open (when it is in no tab) or Detach (closes its pane and leaves it running), Rename and End session.
- The `+` beside the sidebar's Spaces heading opens the "Add a space" dialog. Browse folder (Enter) opens the system folder picker and focuses the new space; on Linux the picker starts in **Settings → General → Default folder for new spaces**. Create new project asks for a name and makes `<New projects folder>/<name>` with an empty git repository in it, then adds and focuses it as a space. The folder card opens to show the location; Change picks another and saves it as **Settings → Sidebar & files → New projects folder** (default `~/projects`). A name that is `.`, `..`, holds a `/`, or names a folder that already exists is refused. Back returns to the first dialog.
- **Clone from URL** in the same dialog takes a Git URL, the link of a page on GitHub, GitLab, Bitbucket or Codeberg, `owner/name` for GitHub, or a whole `git clone` command. An address on the clipboard is filled in. With a GitHub login it also lists your repositories: type to filter, arrows and Enter to pick. The address is checked as you type, and the dialog names the branch it starts on and the folder it makes. A branch's link starts on that branch; a pull request's link starts on it, in a branch `pr-<number>`. If the repository is already in the parent folder, the button opens it instead; if the name is taken by something else, the clone goes to `<name>-2`.
- A clone brings the newest commit first, and its space opens once the files are there. The rest of the history, every branch and tag, follows in the background and ends as a plain `git clone` would. Continue in background closes the dialog and leaves the clone running; its space then joins the sidebar without taking the focus. The status bar shows each clone; click it to stop, retry or dismiss one. History that was stopped, or cut short when Limora closed, starts again at the next launch. git uses your own credentials and SSH keys, and one that would have to ask for a password fails instead.
- Any number of spaces can be open as cards at once. Which are open and which are folded is saved with the window, and opening a session in another space leaves the one you came from open.
- Drag a space to reorder it: an expanded space collapses while dragged, a bar with a ringed end marks where it lands, and the order is saved.
- Hovering a space shows `⋯` (right-click works too) for Edit (its name and icon; an empty name restores the folder's), Copy path, Open in file manager, New worktree… (git spaces), Show hidden worktrees (when any are hidden), Move up, Move down and Remove space.
- A git space lists its repository's worktrees, including ones made in a terminal or by an agent (`git worktree add`), within about a second, whether or not the space is focused. A worktree shows once its `.git` file exists. Once a space shows a linked worktree, every worktree gets a header with its branch (or short commit when detached), the main one first with the lines changed, the others with how many files are uncommitted (`6 changed`), and its sessions under it. In cards and the rail, a line divides each worktree from the one above, and the space's line reads `3 worktrees · 4 tabs`. A worktree with no sessions always shows `+` on its header, and hovering any other header shows it too; it opens a shell in that worktree (the main one's in the space's folder). A space with no sessions shows `+` in place of its fold chevron, which opens a shell in the space's folder. A session's place reads from its worktree's folder (`src`).
- A worktree in a system temporary folder (`/tmp`, `/var/tmp`, `$TMPDIR`) with no tab in it gets no header. It shows as one line, named by its last commit's message, with its age. When the agent that made it is in the sidebar, the line sits under that agent's session; Limora finds the maker by the `git worktree add` in the agent's transcript just before the folder appeared. The rest fold into one line at the end of the space (`2 temporary`, with the newest one's age); click it to show or fold them. Hovering a line shows `+`, which opens a shell there, and its right-click menu is a worktree header's. With a tab in it, a temporary worktree gets a header like any other.
- A worktree that appears after the space was first listed is marked `new` until a tab is opened in it or its header is clicked. One with uncommitted files shows their count in the accent colour instead of the mark. Worktrees present when the space is added, and the main one, are never marked. A folded space shows `new` on its header while any of its worktrees outside the temporary folders is.
- Right-click a worktree header for Hide worktree: its header goes and its sessions show with the main worktree's. The space's menu gets Show hidden worktrees (N), which unhides them all. The main worktree cannot be hidden.
- New worktree… asks for a branch and the branch to start from (the remote's default, `origin/main`, else the main checkout's branch; typing filters the known branches). A branch that exists is checked out as it is; one only on a remote (`origin/release`, or the one remote that has it) is checked out as a local branch tracking it; a new one starts from the base. One already checked out in another worktree is refused. The folder is `<New worktrees folder>/<project>/<branch>`, with `/` and other unsafe characters turned into `-` and `-2`, `-3` added when it is taken; the setting (**Settings → Sidebar & files → New worktrees folder**) defaults to `~/.limora/worktrees`. Under Start in it, pick your shell or an installed agent (the one set as **Settings → Agents → Agent picked first**, else the last one started, else the first found); once git has made the worktree, it opens in a new tab there.
- Right-click a linked worktree's header for Remove worktree…. Uncommitted changes, including new files, block it until "Discard the changes and remove it" is on, and the check runs again on confirm, before any session is ended. A locked worktree is refused. Its running sessions are ended (up to 3 s for them to exit) and checked once more, so files an agent wrote while stopping keep the worktree and show in the dialog; then `git worktree remove` deletes the folder and its tabs close. The branch stays unless "Also delete branch" is on, and even then git deletes it only when it is merged. If git fails, the worktree stays listed and the dialog shows git's message.
- With **Settings → Sidebar & files → Show new worktrees automatically** off, a newly found worktree is saved hidden and unmarked; worktrees already listed are left as they are.
- A worktree removed outside Limora leaves the sidebar once git lists the repository in full without it. Its sessions stay under the space, with the main worktree's.
- Removing asks first, ends the space's running sessions and leaves the folder on disk. Sessions that started before the removal never bring the space back.
- Fields in `spaces.json` this build does not know are kept, so newer per-space settings survive an older build.
- The options button beside the space count holds the sidebar's settings: the layout, the session subtitle (folder, state, or none; an agent's row keeps its state line), **Show branch and changed lines** (on; off shows the space's folder instead), sorting sessions by tab order or by agent activity, and filters that hide tabs without a coding agent, idle sessions, and spaces with nothing running. The focused session and space always show. The same settings are in the settings window.

## Tabs

Each tab holds one or more panes, one session per pane. Every running session gets a tab of its own unless its pane was closed.

- A tab shows a small glyph of its layout with the focused pane filled, the focused pane's name (a custom name, else the title the program set, paths skipped, else the program), and how many panes it holds when more than one. Past four panes the glyph shows only its frame.
- Double-click a tab to rename its focused session; Enter saves, Escape cancels, and an empty name restores the automatic one. Names are saved in `ROOT/tab-names.json`.
- Ctrl+Shift+T starts a new `$SHELL` in the space's folder in a new tab. `+` opens a menu with the shell and every installed coding agent; picking one starts it in a new tab.
- An agent starts as a new shell with its command typed at the first prompt, so it runs with your shell's PATH and setup, lands in the shell's history, and quitting it leaves the shell. Installed agents are found once in the background by asking your login shell for its PATH (bounded at 5 s, checked again at most once a minute when a picker opens). **Settings → Agents → Starting agents** has a field of extra arguments for each installed agent, typed after its name (`--model opus`). Ctrl+Tab and Ctrl+Shift+Tab cycle tabs. Panes stay attached while hidden, so switching back is instant.
- The active tab opens into the panes below it, its lower corners curving out into the tab bar's bottom line.
- The active tab shows `×`; other tabs show it under the pointer, in the same slot where they otherwise show the most urgent status light of their sessions, or amber after a bell. The active tab shows no light, since its panes show their own. A pinned tab has a pin in place of `×`; clicking it unpins the tab, and middle-click does nothing there.
- `×` and middle-click close the tab and end its sessions. Closing asks first when a file is unsaved, or when an agent or a program is running (**Settings → General → Confirm before closing a busy pane**, on). To close a pane and keep its session running, right-click the session in the sidebar and pick Detach. Closing the focused tab moves to its neighbour.
- Right-click a tab to split it, pin it, rename it, mark it with a colour, or close it, the others or those to its right, which ends their sessions too. Closing the others or those to the right skips pinned tabs. Pins and colours are saved with the tab.
- Closing the last tab leaves an empty pane with a button that starts your login shell (Ctrl+Shift+T also works); its menu also lists the installed agents.
- The pointer stays an arrow over the terminal.

## Panes

- Ctrl+Shift+D starts a shell beside the focused pane, Ctrl+Shift+S below it. Ctrl+Shift+[ and ] move focus between a tab's panes, and clicking a pane focuses it.
- Each pane, a tab's only one too, has a thin header with its program's icon, name and folder (and a state light once it is no longer live), then, under the pointer, buttons to split right, split down, maximize and close. **Settings → Panes & layout → Header shows** picks the program, the folder, both (the default) or no header.
- Maximize fills the tab with that pane until restored. Close ends the session and takes the pane out, like Ctrl+Shift+W. A shell that exits closes its pane (**Close the pane when its shell exits**, on); other programs' ended sessions keep theirs until closed.
- Ctrl+Shift+L switches a tab between two layouts of the same panes: **tiled**, splitting the area in rows and columns, and **scrolling**, full-height columns at half the width in reading order on a strip that scrolls sideways and follows focus. The layout is saved with the tab, and **Settings → Panes & layout → Default layout** sets it for new tabs.
- Each pane is a screen inside a dark frame that holds its header. The outline is the accent on the focused pane. While an agent works a highlight sweeps across the title in its header (a header showing no title shows none). While it waits on you the outline fades in and out in the theme's `danger` colour, and no focus outline shows then. A status that wants you is named beside the folder.
- Drag a pane by its header onto another to move it into that place; the panes in between shift along and the layout keeps its shape. In a tiled tab, dropping it near a pane's edge splits that side instead (**Split by dropping on a pane edge**, on).
- Drag the gap between tiled panes to resize them; a double click there evens them out.
- Drag a one-pane tab from the tab strip down onto a pane to merge it into the current tab: an outline shows where it will split in, and the dropped pane is focused. A split that would leave a pane below its minimum size is refused, from the keyboard too; **Settings → Panes & layout** sets the minimum (320 × 150 px by default).
- Ctrl+Shift+W ends the focused pane's session and closes the pane, asking first as closing a tab does.
- **Alt sends an Escape prefix** (on, in **Settings → Keyboard**) can be turned off so Alt+key reaches programs without the leading Escape.
- A right-click menu opens at the cursor, below and to the right when it fits there; near the bottom or right edge it opens above or to the left instead. A menu that fits on neither side goes where it sticks out less and slides back into the window.
- A button's menu (a space's **…**, Files' **…**, the new-tab **+**, a settings dropdown) opens below the button, or above it when there's no room below.
- Popup menus close on a click outside them. A right-click outside also closes one, and a right-click on another session, tab or space opens that target's menu in place.

## Files and the status bar

- **Files** (Ctrl+Shift+E) lists the focused session's current directory with git badges (`M`, `A`, `D`, `U`). Ignored entries are dimmed and folders expand in place. Open folders and how far the list is scrolled are kept per directory and come back after a restart; Collapse all folds only the directory shown. Each file shows its type's icon in the type's colour (the `devicons` set, drawn with the built-in Nerd Font); a type it does not know gets a plain file icon. It follows `cd` within about a quarter second and switches with the focused pane. The list stops at 2,000 entries. The sidebar icon at the left of the panel's header hides it, and the same icon at the right of the tab strip brings it back. Ctrl+Shift+B hides the sidebar.
- The panel's top row names the folder and its branch. In every tab but Files it also shows `⇣N` and `⇡N` buttons that pull and push while the branch is behind or ahead. Pull only fast-forwards; when the branches have diverged, git's error shows. Under it are four tabs: **Files**, **Changes** (with how many files changed), **History** and **PRs** (with how many are open). Where the names do not fit, only the open tab shows its name; resting the pointer on an icon names it. The ⋯ menu beside the tabs has Collapse all folders (Files), Reload (Files and Changes), Find commits (History), show dotfiles, dim ignored files, copy the folder path and open it in the file manager. In Changes, History and PRs it also has Fetch, Pull and Push and, when they apply, Stash changes, Restore stash, Stage all, Unstage all and Discard all changes…. PRs adds Reload, Open on GitHub, and Sign out of GitHub for a pasted token.
  - **Files**: the search field has its options under it: whether to match file **Names** or file **Contents**, Match case, Whole word, Regex, and a sliders button for the **Only** and **Skip** file filters. ↑/↓ pick a match and Enter opens it. A search shows up to 200 matches, at most 5 lines a file. It skips `.git`, `target`, `node_modules`, `venv` and `.venv`, and Contents also skips files over 1 MB. In the tree, a changed file shows its git letter and a folder with changes inside shows a dot.
  - **Changes**: the uncommitted files in **Staged** and **Unstaged** groups, each with its file count, lines added and removed (new files included) and buttons to unstage all, or discard and stage all. A file opens its diff; under the pointer it shows Unstage, or Discard and Stage. Right-click a file for Open diff, Open file, Stage or Unstage, Discard changes…, Add to .gitignore (new files), Copy path, Copy relative path and Open containing folder. Discarding always asks first. Under the list, a message box commits: Enter or the button commits the staged files, or every change when nothing is staged; **Amend** rewrites the last commit, starting from its message. A running command and git's error show above the box; click the error to dismiss it.
  - **History**: the branch's commits, newest first, under **Not pushed**, **Today**, **Yesterday**, **This week**, **This month** and **Earlier**. Each shows its branch, remote and tag names, author, age, and lines added and removed; clicking one opens its diff. The dot beside a commit is a ring for the newest, filled while the commit is not pushed, and grey once it is. Commits a merge brought in are not listed, only the merge. The first 50 commits load; **Load more** at the end loads 50 more. Right-click a commit for Open diff, Open on the remote's site (GitHub, GitLab and others), Copy commit ID, short ID or summary, Create branch here…, Create tag here…, Check out commit… (detached), Revert commit, Undo commit (the newest, unpushed commit, keeping its changes staged) and Reset branch to here… (its later changes stay, unstaged). **Find commits** in the ⋯ menu filters the loaded commits by summary, author, the start of the id, or ref name; when none match, it says how many it looked at and **Load more** looks further back. **Settings → Sidebar & files → Default tab** picks the tab a new window opens on.
  - **PRs**: the pull requests of the folder's GitHub repository (`upstream` when there is one, else `origin`). A card at the top is for the branch checked out: its pull request with checks, review and Merge…, or, with commits its base lacks, **Create pull request** (**Push and create** when the branch is not pushed yet). Below are the **Open**, **Merged** and **Closed** ones, the open ones grouped as **Needs your review**, **Yours** and **Others**, each with its lines, comments, review and checks. The search field matches number, title, author, branch and label. The first 50 load; **Load more** goes to 100. While it shows and Limora is in front, the list reloads every 90 seconds, or 30 while checks run. Right-click one for Open, Open on GitHub, Check out its branch, Copy link, Copy branch name and, where GitHub allows it, Merge…, Convert to draft or Mark as ready, Close… or Reopen.
- A pull request opens in a tab, which splits and moves like any other and comes back after a restart. **Conversation** has whether it can merge, the description, comments, reviews and review threads (a resolved thread is folded; its file name opens the file at that line). **Files** is its whole diff, **Commits** opens each commit's diff, and **Checks** lists up to 100 checks and can run the failed ones again. What is left out of the comments, commits or checks is counted, with a note that it is on GitHub. The buttons on top check out its branch, merge it (merge commit, squash or rebase, as the repository allows), merge it once ready, or update its branch. At the bottom, **Write a comment** and **Review** open a box that sends a comment, an approval or a request for changes, each with its own button; Ctrl+Enter always sends a comment. Reply and Resolve are in each thread.
- Pull requests need a GitHub login: `GH_TOKEN` or `GITHUB_TOKEN`, else the login of GitHub's `gh` command, else a token pasted in the PRs tab or the Clone from URL dialog, which is kept in the system keyring. The whole app shares it. `gh` itself is not needed. Requests go through `curl`.
- Right-click a row in Files for **New file**, **New folder**, **Copy path**, **Copy relative path**, **Duplicate**, **Open**, **Open containing folder**, **Rename** and **Move to trash…**; right-click empty space for the folder itself. New entries and renames are typed in place (Enter keeps, Escape cancels); a new file opens in a tab. Renaming or dragging a file or folder that has tabs open saves their edits first, then the tabs follow it to the new path; if a save fails, nothing moves. Nothing is overwritten: a taken name is refused and the reason shows above the list. Duplicates are named `name copy.ext`, then `name copy 2.ext`. Trash goes through `gio trash` (`/usr/bin/trash` on a Mac), so it can be restored; tabs open on what was trashed are saved first, then closed.
- Drag a row onto a folder in Files to move it there, onto a file to move it beside that file, or onto empty space to move it to the top folder. A folder cannot go inside itself, and a move between drives is refused.
- Drag a file from Files onto the tab strip to open it as a new tab where it lands; a row from Changes or a commit opens its diff, a pull request opens its tab, and a folder opens a terminal in it. A file already open is focused instead. Dropped anywhere on a terminal, the path is typed, or a commit's short id, or a pull request's address. **Settings → Editor → Open files and diffs as** picks a new tab (the default) or a split beside the focused pane; a split with no room left opens a tab.
- **Settings → Editor → Open files in** set to Editor command opens files clicked in Files or in a terminal with your own editor instead. **Editor command** (default `$EDITOR {file}`) is the command; `{file}`, `{line}` and `{column}` are filled in, and a command without `{file}` gets the path last. Images still open in Limora, and with no editor set the file opens in its default app.
- A diff's buttons switch between inline and side by side, wrap long lines, hide whitespace changes and fold every file. It shows up to 400 files.
- Files over 32 MB, binary files and files that are not UTF-8 are not opened as text. Closing a tab with unsaved edits asks whether to save them.
- An open file follows changes made elsewhere. A tab with no unsaved edits reloads and stays clean. A tab with unsaved edits takes the outside change in when it touches other lines, so saving keeps both; when both changed the same or neighbouring lines, a banner asks which to keep.
- File and diff tabs use the terminal's font, size and caret blink until **Settings → Editor** sets them apart. A chosen size follows the window zoom like the terminal's, and the line height stays the terminal's multiple. Tab size (2, 4 or 8, default 4) sets how wide a tab shows and how many spaces the Tab key inserts; **Indent with** switches Tab and Enter to a tab character.
- Typing `(`, `[`, `{` or a quote also types its closer when the next character is a space, a closer, `,`, `;`, the end of the line, or the quote that ends the string the caret is in (`"|"` becomes `"(|)"`); before a word or an opening quote it types alone; a quote after a letter (`it's`) stays single. Typing a closer steps over the one after the caret, unless its line opens more than it closes (`f(g(|)`), where the closer is typed. Backspace between an empty pair deletes both, Enter between brackets puts the closer on its own line, and a selection gets wrapped. IME input is never paired.
- Alt+click adds a caret, and typing goes to every caret. A double click takes the word, a triple click the line.
- Ctrl+F opens a find bar above the file, starting from the selected text; Ctrl+H opens it with a replace box. Enter or F3 goes to the next match and Shift+Enter or Shift+F3 to the previous one, Alt+Enter puts a caret on every match, and Alt+C, Alt+W and Alt+R switch Match case, Whole word and Regex. In the replace box Enter replaces one match and Ctrl+Enter all. Escape closes the bar.
- **Minimap** (on) draws an overview of the file beside the scrollbar; click or drag it to scroll. It hides in a narrow pane.
- Holding Ctrl over a file path or web address underlines it; Ctrl+click opens it, the file in a tab and the address in the browser. A relative path is looked for beside the file, in the `include` and `src` folders there, then in each folder above (up to 7) and their `include` and `src` folders, so `#include "a/b.h"` resolves. With a language server running, holding Ctrl over a name underlines it too, and Ctrl+click or F12 goes to its definition: in a tab at the name, or in a list when there are several. On the definition itself, Ctrl+click lists where the name is used instead; Shift+F12 lists the uses from anywhere. The list shows each use's file, line and text, current file first (up to 500); Up and Down pick one, Enter or a click opens it, Escape closes it. **Ctrl+click goes to definition** (on) turns off the name underline and jump; file paths and addresses still open.
- Resting the pointer on a name or symbol for 300 ms shows a card with its type and docs from the language server, and any errors or warnings on it. Spaces and the empty space past a line's end show nothing. The card stays while the pointer moves onto it, so a long one can be scrolled, and closes 300 ms after the pointer leaves both; a new name replaces it only once the pointer rests there. **Hover info** (on) turns it off; `editor.hover_delay` in `settings.json` sets the wait (0 to 2000 ms). Text in the card cannot be selected.
- Right-click shows a menu for what is under the cursor, each entry with its shortcut; right-clicking outside the selection moves the caret there first. Inside a selection: Cut, Copy, Paste. On a name in code (not a keyword, comment, string or number) with a language server running: Go to Definition and Find References, then Cut Line, Copy Line and Paste. On other text: Cut Line, Copy Line and Paste. On a blank line: Paste. Every menu ends with Select All and, when the file has a formatter, Format Document. Paste shows only when the clipboard holds text, and nothing that edits shows in a read-only file.
- **Word wrap** (off by default) wraps at the editor's edge after the last space that fits, mid-word for a word wider than a row; up and down move by screen rows, and the minimap hides meanwhile. Files over 4 MB scroll sideways instead. **Show whitespace** (off) draws a dot in each space and an arrow across each tab, both sized with the editor font.
- **Auto save** (off) saves a file once typing pauses for the delay (default 1000 ms, 200 to 10000).
- Ctrl+Shift+I or Format Document in the right-click menu formats the file as one undo step, replacing only the span that changed. JavaScript, TypeScript, JSON, CSS, HTML, YAML, Markdown, Vue, Svelte and GraphQL go through Oxfmt (the project's own from `node_modules/.bin` when it has one, as formatting is asked for), with the nearest `.oxfmtrc.json` or `.oxfmtrc.jsonc` in the project; Python goes through Ruff, with its own config lookup; everything else through the language server. A formatter's error (a syntax error, say) shows above the file and leaves the text alone; the next edit clears it. `editor.formatter` in `settings.json` set to `"server"` sends every file to its language server instead. **Format on save** (off) formats before Ctrl+S saves, waiting at most 2 seconds; a slower format is dropped, the file is saved as it was, and the banner says so. Auto saves are never formatted.
- **Use language servers** (on) gives errors, completion (as you type, or Ctrl+Space), hover and formatting, for Rust, Python, TypeScript and JavaScript, Go, C and C++, Lua, shell, JSON, CSS, HTML, TOML, YAML, Zig and Nix. Each language has servers in order of preference, and a file gets the first one that is installed or can be downloaded. A server is looked for on PATH, then in `$XDG_DATA_HOME/limora/language-servers/bin`, then among Limora's downloads; a rustup `rust-analyzer` whose component is missing is skipped. Programs in a project's `node_modules` never start as servers, so opening a file never runs the project's own code. A server starts when the first file of its language opens and is shared by every file of that project; one that supports several workspace folders serves every project. It runs at nice 10 so indexing never slows typing, and stops two minutes after its last file closes, so reopening a file does not index again. Files over 4 MB get no language server. Turning the setting off or on applies to open files at once.
- **Settings → Editor → Language tools** lists what each language uses: rust-analyzer for Rust, TypeScript 7 (`tsc --lsp`, no Node needed) for JavaScript and TypeScript, Pyrefly for Python, Ruff for Python formatting and Oxfmt for web files. Each row says whether your own install is used (with its path), Limora's download (version and size, with **Remove**; a file open in it fetches it again, or falls back to what else is installed), or neither yet; the foot shows the space downloads take and **Show folder**. The list is worked out each time Settings opens.
- **Download missing tools** (on) fetches one of those the first time a file needs it and nothing it stands in for is installed. Each is a pinned version, from GitHub releases or npm, checked against its SHA-256 before it is unpacked into `$XDG_DATA_HOME/limora/language-servers/<name>/<version>`; a new Limora version that pins a newer one removes the old. The status bar shows **installing** meanwhile, and a failed download shows **failed** with the reason; Restart in its menu tries again. The menu's **Source** says where a server came from: Limora's download or the system. With the setting off, copies already downloaded are still used. Downloads need `curl` and an x86-64 or ARM64 glibc system, or an Apple Silicon Mac.
- A search in Files runs again when a searched file is added, removed or written, checked with the workspace refresh every 3 seconds while the sidebar is shown.
- **The status bar** starts with the [agents](#agent-status), then shows the current directory (shortened to 32 characters; hover for the full path, click to copy it), the git state of the repository that directory is in, and any error. The git state shows the branch, then `⇡` commits to push and `⇣` to pull, `~` changed files with lines added and removed, a bold red `!` for conflicts and a box icon for stashes, each only when non-zero. Clicking the branch opens a menu above it: a filter, the current branch with what it tracks and its last commit, then the other local branches, most recently committed first, with the age of each one's last commit. A long list scrolls. Type to narrow it, ↑/↓ to pick, Enter or a click to switch, Esc to close. Switching works like `git switch`: changes come along unless they would be overwritten, and then nothing changes and the menu shows git's reason. Clicking the counts after the branch opens the changes menu: how many files changed and the lines added and removed, View all changes (the uncommitted diff) and Show in Changes panel, then Stage all (`git add --all` for the whole repository), Stash changes (new files included), Push when there are commits to push, and Discard all changes…. Discard asks first: tracked files go back to the last commit and new files are deleted unless **Keep new files** is on, in which case they stay, unstaged. Ignored files are never touched. A failed action leaves the menu open with git's message. Esc steps back from the confirmation, then closes the menu. With a file focused, it shows that file's language server and its state: a green dot when running, amber while starting, red with **failed**, grey when stopped. Clicking it opens a menu above it with the project, language, command, the reason a server failed (its exit code and last error line) and its recent output, with Restart (or Start), Stop and Copy log; restarting or stopping acts on every open file sharing that server. Its right end shows [plan usage](#plan-usage). **Settings → Status bar** turns the folder, branch, changed files, agents, usage meters and a clock (off by default) on or off, and makes the bar compact or hides it.

## Images

PNG, JPEG, GIF, WebP, BMP, ICO, TIFF, QOI, TGA, DDS and SVG files open in a viewer tab instead of the text editor.

| Input | Action |
| --- | --- |
| Wheel | Zoom around the pointer |
| Drag | Pan |
| Double-click | Toggle real size and fit |
| `+` / `-` | Zoom in / out |
| `0` or `F` | Fit |
| `1` | Real size |
| Arrows | Pan |
| `B` | Cycle the background behind transparent areas |
| `R` | Reload |
| Ctrl+C | Copy the image (not ICO, QOI, TGA or DDS) |

- Zoom runs from 2% to 3200%, where 100% is one image pixel per screen pixel. A large image opens fitted and is never enlarged beyond real size.
- An SVG is drawn at 2048 pixels on its longer side (more for a larger SVG, at most 16 megapixels), so it stays sharp when zoomed. Its size, zoom and pixel coordinates are in its own units, and it opens fitted to the tab, enlarged if small. Text in it uses the system's fonts. The toolbar's Source button shows its text in the editor, and Preview there goes back to the picture, saving unsaved edits first.
- Panning may move the image past the edges until 96 logical pixels of it remain in view.
- The bar at the foot of the viewer shows size, aspect ratio, megapixels, format, colour depth and file size, plus the coordinates and colour of the pixel under the pointer.
- Photos are turned upright by their EXIF orientation. The tab reloads when the file changes.
- The `…` menu offers Open containing folder, Open in default app, Copy image, Copy path and Reload.
- Files over 512 MB or 150 megapixels are refused, with an option to open them in the default app.
- Only the first frame of an animated GIF shows. There is no rotate or flip, and zoomed-in pixels are smoothed rather than blocky.

## Zoom and default size

- **Zoom** scales the whole window, terminal text included: Ctrl+= and Ctrl+-, also while a terminal has focus. **Settings → Terminal → Keep size when zooming** (off) leaves terminal text out of it. Zoom runs from 50% to 250% in steps of 10%. It is remembered per monitor unless **Remember zoom per monitor** is off; Ctrl+0 returns to the default.
- Ctrl+Shift+= / Ctrl+Shift+- change the terminal text size a point at a time, and that of files and diffs unless they have their own; Ctrl+Shift+0 puts it back.
- **Default size** follows the monitor's physical density on Wayland and X11, so text keeps the same apparent size: 100% at about 110 logical pixels per inch on a desktop monitor (135 on a laptop panel, 30.5 on a TV), between 80% and 160%. The terminal font starts at 17px times that factor.
- When a monitor reports no believable physical size, Wayland falls back to logical height (100% at 1440 pixels tall, between 85% and 160%) and X11 to 100%. On a Mac it is always 100%.

## Keyboard shortcuts

These are the defaults. Each can be rebound in **Settings → Keyboard**, takes effect at once and works from a terminal, a file or a diff; programs in the terminal never see it.

On a Mac the app's shortcuts use Cmd, and Ctrl goes to the program in the terminal. The rest of this page names the Linux keys: on a Mac, look them up here, and read any other Ctrl as Cmd and Alt as Option.

| Linux | Mac | Action |
| --- | --- | --- |
| Ctrl+Shift+T | Cmd+T | New tab |
| Ctrl+Shift+Tab | Cmd+Shift+[ | Previous tab |
| Ctrl+Shift+D | Cmd+D | Split to the right |
| Ctrl+Shift+S | Cmd+Shift+D | Split below |
| Ctrl+Shift+W | Cmd+W | End the session and close its pane |
| Ctrl+Shift+[ and Ctrl+Shift+] | Cmd+[ and Cmd+] | Focus the previous or next pane |
| Ctrl+Shift+L | Cmd+Shift+L | Tiled or scrolling layout |
| Ctrl+Shift+B | Cmd+B | Show or hide the sidebar |
| Ctrl+Shift+E | Cmd+Shift+E | Show or hide the Files panel |
| Ctrl+Shift+F | Cmd+F | Find in the terminal |
| Ctrl+=, Ctrl+- and Ctrl+0 | Cmd+=, Cmd+- and Cmd+0 | Zoom in, out, back to the default |
| Ctrl+Shift+=, Ctrl+Shift+- and Ctrl+Shift+0 | Cmd+Shift+=, Cmd+Shift+- and Cmd+Shift+0 | Terminal text bigger, smaller, back to the default |
| Ctrl+, | Cmd+, | Settings |

These are fixed:

| Where | Linux | Mac | Action |
| --- | --- | --- | --- |
| Any pane | Ctrl+Tab | Cmd+Shift+] | Next tab |
| Terminal | Ctrl+Shift+C and Ctrl+Shift+V | Cmd+C and Cmd+V | Copy, paste |
| Terminal | Shift+PageUp and Shift+PageDown | the same | Scroll a page |
| File | Ctrl+S | Cmd+S | Save |
| File | Ctrl+F and Ctrl+H | Cmd+F and Cmd+Option+F | Find, find and replace |
| File | F3 and Shift+F3 | the same | Next and previous match |
| File | Ctrl+Z and Ctrl+Shift+Z | Cmd+Z and Cmd+Shift+Z | Undo, redo |
| File | Ctrl+Space | the same | Completion |
| File | F12 and Shift+F12 | the same | Go to definition, list the uses |
| File | Ctrl+Shift+I | Cmd+Shift+I | Format |
| App | | Cmd+H, Cmd+M and Cmd+Q | Hide, minimize, quit |

The image viewer's keys are under [Images](#images).

## Settings

Ctrl+, opens Settings. A change applies at once and is saved in `$XDG_CONFIG_HOME/limora/settings.json` (default `~/.config/limora/settings.json`), which holds only what differs from the defaults. **Settings → Advanced** opens that file or its folder, and resets everything in it.

The **Core** page is the exception: its settings belong to the core and are kept in the data folder, where [`lc`](cli.md) uses them too. The session limit and the commands to run again count at once; the core limits count once the core restarts and the window opens again.

| Page | What it sets |
| --- | --- |
| General | What a launch reopens (every space, the last one, or nothing) and whether running sessions rejoin it, the folder the space picker starts in, the time format, questions before closing, update checks |
| Appearance | Color mode, accent, interface font, zoom, density, corner radius (panes have their own), animations |
| Terminal | Font, cursor, minimum contrast, images, padding, scrollback rows, wheel and scrollbar, mouse and clipboard, bell |
| Themes | The theme for dark and light mode, your own themes, the terminal's background, pane opacity, dimming of inactive panes |
| Panes & layout | Default layout, minimum pane size, gap, where a new pane opens, the pane header, dragging, the shell, its arguments and its folder, and closing a pane when its shell exits |
| Sidebar & files | The sidebar's side, layout, rows, sorting and filters, the folders for new projects and worktrees, the Files panel |
| Editor | How files open, text, wrapping, saving, language servers and tools |
| Agents | The agent picked first, arguments, detection, alerts, permissions, resuming after a restart |
| Status bar | Its items, a clock (off by default) and its size |
| Keyboard | The shortcuts that can be changed, and whether Alt sends an Escape prefix |
| Advanced | `settings.json`, whether sessions outlive the window, log level, clearing cached data |
| Core | Whether the core runs, with a button that restarts it, the memory and CPU limit new sessions start with, the commands to run again after a restart, and every limit in `core.json` |
| About | Version, checking for updates, licenses |

Each setting is saved under its own key, such as `terminal.cursor`. Three sizes have other names and follow the monitor until set:

| Key | Meaning |
| --- | --- |
| `display_zoom` | Per-monitor zoom |
| `ui_zoom` | 0.5 to 2.5, used where no monitor zoom is saved, or everywhere with **Remember zoom per monitor** off |
| `terminal_font_size` | 8 to 40 |

- **Animations** on Auto follows KDE's animation speed or, where that is not set, GNOME's animation setting, read once at launch. On a Mac, Auto leaves them on.
- **Check for updates automatically** (on) asks GitHub for a newer release once at launch, through `curl`. One it finds shows in the status bar as a link to its page; nothing is downloaded. Beta and Nightly both include pre-releases. **About** checks on demand.

## Light and dark mode

**Settings → Appearance → Color mode** is Dark (the default), Light or System, which follows the desktop, also when it changes while the window is open. In light mode, picked colours that are too pale to read (the accent, tab and space colours, file icons) are darkened, keeping their hue, and program icons drawn in pale grey turn dark grey.

Each mode has its own theme, picked in **Settings → Themes**, where **Editing** switches between the two. The page opens on the mode that is showing.

- Limora Dark is the default for dark mode and Limora Light for light mode. 50 more are built in, and you can make or import your own: see [Themes](themes.md).
- **Background** set to Match interface puts the interface's own background behind terminal text instead of the theme's.
- Programs are told these colours, so ones that adapt to light or dark pick the right one: the text and background colours when they ask (OSC 10 and 11), whether the terminal is light or dark (`CSI ? 996 n`), and a notice when that changes if they turned on mode 2031. A program that asks only when it starts keeps its colours until it is restarted. Sessions started by an older build are not told.

## The terminal

- The terminal renders the engine's cells with colors, text styles, wide and combined Unicode, and the cursor. The grid follows the pane size.
- Keyboard input and paste go through the engine's encoders. Wheel and Shift+PageUp/PageDown scroll local scrollback. Mouse reports go to programs that enable mouse tracking; hold Shift to select text instead. Ctrl+Shift+C/V copy and paste.
- Right-click opens the pane's menu: Copy (with a selection), Paste, Find, Split right, Split down and Close pane; over a link it opens the link's actions. With **Right-click pastes** on, right-click pastes and Ctrl+right-click opens the menu. Right-clicks are never sent to programs that take the mouse.
- **Links and file paths** (on) underline a web address, an OSC 8 hyperlink or the path of an existing file or folder under the pointer, with a hint beside it. Ctrl+click or a middle click opens it: an address in the browser, a file in a tab at its `:line:column`, a folder in the file manager. Ctrl+Shift+click opens a file in its default app, and a plain click shows its actions (open in the editor or the default app, show in folder, copy). Over a program that takes the mouse, the underline shows only while Ctrl is held and a plain click goes to the program. Relative paths resolve against the shell's folder and `~/` against your home. A path a program broke onto the next row itself, such as an agent's `Read(…)` line or an indented list item, opens from either row when the joined path exists. With Claude Code in front in a pane, `[Image #N]` opens that pasted image: Claude's own record of the process (`~/.claude/sessions/<pid>.json`) names the conversation, whose images Claude keeps under `<tmp>/claude-<uid>/<project>/<conversation>/images`.
- **Find** (Ctrl+Shift+F) opens a bar at the top right of the pane that searches the whole session as you type, starting from the selected text if it is on one line. Every match is highlighted and the current one is outlined; the bar counts them (`3 of 12`, up to 10,000). Matches in the rows in memory show at once, and older ones are added as the recording is read. Enter goes to the next match up, toward older output, and Shift+Enter back down, wrapping at both ends; a match off screen scrolls into view. Alt+C, Alt+W and Alt+R switch Match case, Whole word and Regex. While the bar is open, new rows are searched about every 120 ms (rows already in scrollback are not searched again), and the current match stays on its text when the oldest scrollback is dropped. Escape closes it and returns to the terminal.
- The cursor does not blink unless **Settings → Terminal → Blink** is on. The wheel scrolls three rows per notch times **Wheel speed** (1, up to 10), or times **Wheel speed with Alt** (5, up to 20) while Alt is held. **Smooth scrolling** (on) eases each notch in and lets a touchpad move the scrollback by pixels, settling on a whole row when it stops; off, it moves by whole rows.
- **Wheel in full-screen programs** (on) sends Up and Down arrow keys to a full-screen program that does not ask for mouse reports, one for each row the wheel would move the scrollback: `less` and `man` scroll, `nano` moves the cursor. A program can turn it off itself (alternate-scroll mode, `CSI ?1007l`).
- Terminal rows are 1.3x the font size unless **Line height** says otherwise. Box-drawing, block and Powerline characters are drawn to fill the whole cell, so TUI borders join without gaps.
- **Scrollback rows** (10,000 by default, 5,000 to 50,000) is how many recent rows a pane keeps in memory. Scrolling up past them loads older ones from the recording, back to the session's first line.
- **Inline images** (on) draws pictures programs send with Kitty graphics (`kitty +kitten icat`, image previews in file managers and editors), including images placed with Unicode placeholders, which are fitted and centred in their cells as Kitty does. A Kitty image may name a file to read (`t=f`), as Claude Code does for pasted images; output from any program can therefore have Limora read a file you can read and show it, as Ghostty and kitty allow. Temporary-file and shared-memory images are not read. A recording replayed after the file is gone shows no image there. It also draws Sixel images (`magick file.png sixel:-`, `chafa -f sixels`), which the terminal advertises in its device attributes (`CSI ?62;4;22c`): each one is shown at its pixel size where its sequence ended, and the cursor moves to the line below it, at the column it started from. Pixels a Sixel image leaves unset stay transparent, an image over 4096 pixels on a side is cut there, and one still over about 8.4 million pixels, or with more than 8 MiB of Sixel data, is not drawn. Sixel display mode (DECSDM) and color register reports (XTSMGRAPHICS) are not supported. iTerm2 inline images are not drawn.
- IME composition is shown at the cursor and sent on commit.
- Geist, JetBrains Mono and Symbols Nerd Font are built into the app (`assets/fonts/`), so nothing needs installing. Nerd Font icons in the terminal are drawn from Symbols Nerd Font and fitted to their cells.
- **Let programs write the clipboard** (on) lets a program in an open pane copy with OSC 52, as tmux, Neovim and fzf do. History shown on attaching or after a restart never touches the clipboard.

## Closing and reconnecting

- Closing the window detaches everything: the shell keeps running and the next `limora PATH` reattaches to it. With **Settings → Advanced → Keep sessions alive after quitting** off, closing ends every running session instead, asking first unless **Confirm before quitting** is off.
- With unsaved file edits, closing asks first, from the app's own button or the desktop's (Alt+F4, the taskbar).
- Closing saves the layout and ends the process at once, without releasing the window first. The NVIDIA Vulkan driver has hung while releasing it, which got the window killed as not responding.
- While the coordinator is unreachable the window keeps the last state, disables input and reconnects on its own. Input is never queued or retried. Closing the window waits for the coordinator only when it has to end the sessions. A closed pane gets half a second to detach, in the background.
- Ended or offline sessions stay readable.
- Like the CLI, the window takes the session's single controller, so a second window on the same session is refused.

## Coming back after a restart

A reboot kills every shell and program. When `limora` next opens a window, each pane of the saved layout whose session died that way comes back in the same tab and split:

- Its history is kept, with a dim `restored after restart` line under it. What a full-screen program had drawn below its cursor (a status line, the rest of an input box) is erased, and its scroll region is reset.
- A shell starts in the folder it was last in, and the session stays in the space it was in. If that folder is gone (a removed worktree, a deleted folder), it starts in the space's folder instead, and only in your home folder when no space holds it.
- If a coding agent was in front, it is resumed in its own conversation (`claude --resume ID`, `codex resume ID`, typed into the shell so quitting leaves you at a prompt). Arguments from **Settings → Agents** or the original command are not added. The command is typed once the shell reads a command line: a shell whose startup asks something first (an update prompt, a passphrase) gets it after you answer. A shell without a line editor (`sh`, `dash`) cannot be told apart from a question and gets it once its output goes quiet. The id is the one the agent reported, never the folder's latest conversation: `--resume latest` and `--resume 3` are not ids. An agent with no reported id gets a shell and a note saying so.
- Another program (`npm run dev`, `vim`) runs again if it is in **Settings → Core → Commands to restore**, the core's own list, which `lc restore` edits too. The core starts those sessions itself, as soon as it runs, and also when a session's worker crashes; an open pane then goes on in the new session. What matches is in the [CLI reference](cli.md#commands-to-run-again). Any other program is not run: its pane gets a shell and a note, `restored after restart · npm run dev was running`.

The id comes from a hook or plugin in the agent's own settings, or from the agent's command line when it was started with one (`claude --resume ID`). With **Settings → Agents → Resume agents in their conversation** on (the default), the window adds them when it starts, for every agent whose config folder exists. Hooks are for session detection only: the session's start and each prompt (`SessionStart` and `UserPromptSubmit`, `BeforeAgent` for Gemini), so an agent that reloads its hooks while running, as Claude Code does, reports on its next prompt. A run that answers and quits (`claude -p`, `codex exec` and the like) is not resumed, and neither is a conversation whose transcript was never written (closed before its first message).

| Agent | Program | What Limora adds | Resumed with |
| --- | --- | --- | --- |
| Claude Code | `claude` | session hooks in `~/.claude/settings.json` (`$CLAUDE_CONFIG_DIR`) | `--resume ID` |
| Codex | `codex` | session hooks in `~/.codex/hooks.json` (`$CODEX_HOME`) | `resume ID` |
| OpenCode 2 | `opencode`, `opencode2` | TUI plugin `limora-opencode/`, listed in `cli.json`, in OpenCode's config folder (`$OPENCODE_CONFIG_DIR`), only when `cli.json` exists (OpenCode 2 creates it on its first start) | `--session ID` |
| Gemini CLI | `gemini` | session hooks in `~/.gemini/settings.json` | `--resume ID` |
| Qwen Code | `qwen` | session hooks in `~/.qwen/settings.json` (`$QWEN_HOME`) | `--resume ID` |
| Factory Droid | `droid` | session hooks in `~/.factory/settings.json` | `--resume ID` |
| Cursor CLI | `cursor-agent`, `agent` | `sessionStart` hook in `~/.cursor/hooks.json` (`$CURSOR_CONFIG_DIR`) | `--resume ID` |
| Copilot CLI | `copilot` | `~/.copilot/hooks/limora-resume.json` (`$COPILOT_HOME`) | `--session-id ID` |
| Kimi Code CLI | `kimi` | `[[hooks]]` tables at the end of `~/.kimi/config.toml` (`$KIMI_SHARE_DIR`), only when the file exists | `--resume ID` |
| Hermes | `hermes` | plugin `~/.hermes/plugins/limora-resume/`, one `- limora-resume` line under `plugins.enabled` in `config.yaml` (`$HERMES_HOME`) | `--resume ID` |
| pi, omp | `pi`, `omp` | extension `extensions/limora-resume.ts` in `~/.pi/agent` (`$PI_CODING_AGENT_DIR`), `~/.omp/agent` | `--session ID`, `--resume ID` |
| Amp | `amp` | plugin `plugins/limora-resume.ts` in `$XDG_CONFIG_HOME/amp`, else `~/.config/amp` | `threads continue ID` |

Claude Code, Codex, OpenCode and omp are checked end to end against the real CLI. Hermes's plugin is checked by calling it directly. The rest (pi, Gemini, Qwen, Droid, Copilot, Cursor, Amp, Kimi) are built from each agent's documentation and not yet run against it.

Nothing is written for an agent whose config folder does not exist. In settings files, other keys and hooks are kept, the first change to a JSON file leaves a `.limora-backup` copy (Kimi's `config.toml` and Hermes's `config.yaml` get none), a file that is not valid JSON is left alone, and only Limora's entry is ever removed. Turning the setting off removes every entry and file Limora added, the backups included. A file whose content is back to the backup's gets the backup's exact bytes, so it is as it was before; one edited while the setting was on keeps the edit and loses only Limora's entry (in Cursor's `hooks.json`, a `version: 1` Limora added stays). A settings file Limora created is removed, and so is a folder it made for a plugin or extension once that is empty; those folders are noted in `$XDG_CONFIG_HOME/limora/agent-hook-folders.json` while the setting is on, so an empty folder of yours is never removed. A Hermes `plugins.enabled` written as a flow list (`[a, b]`) is not edited. The hooks do nothing outside a Limora session. Hermes reports on a conversation's first turn, so one closed before any prompt is not resumed. A Kimi `config.toml` that writes `hooks = [...]` inline is not edited. Aider, Goose and Crush are not resumed: they either have no conversation id or no supported place for the hook.

## Agent status

Programs report what they are doing through the [Program Status Protocol](https://www.superlogical.com/rex/docs/build/program-status) (OSC 7501): idle, working, blocked (with `permission`, `question` or `auth`), done or error, with an optional message and progress.

- The worker answers the protocol's feature query, so Claude Code (2.1.295 and later), Codex and OpenCode 2 report on their own. OpenCode 1.x does not and has no status.
- An idle report that replaces working or blocked counts as a finished turn, since some programs, OpenCode 2 among them, report idle rather than done.
- Reports are saved with the session and appear as `process.status` in `status`, keyed by record id.
- Working, blocked and idle records end with their program: on exit, at the next shell prompt (`OSC 133;A`), or within half a second of the reporting process group disappearing. Each record keeps its own reporter, so one program ending leaves another's status; a report read after its program exited, with the shell back in front, goes to that program. Done and error stay until replaced or cleared.
- A program that reports nothing has no status, which is not the same as idle. Status changes alone are saved at most ten times a second.
- `tests/fixtures/fake-agent.sh` runs one scripted turn for trying this by hand.

The window shows each session's most urgent record beside it in the sidebar and on its tab: amber while it needs you, green while it works, and the accent (red for an error) for a result you have not seen. A result counts as seen once its session is focused with the window in front, or, with **Settings → Agents → Mark results read when the pane gets focus** off, once you click in its pane; that is kept in `state.json`.

**Settings → Agents → Detection**: with **Recognize coding agents** off, no session shows agent status or alerts. Turning off Claude Code, Codex or Gemini CLI hides the status of sessions running that agent (by the program in front, the session's program or the report's `app`). Other programs that report status keep it. **Other program names** (comma-separated) count as agents alongside the built-in ones, for **Name tabs after the agent's task**: with that off, an agent's tab and sidebar row are named after the agent's program instead of the title it sets.

**Settings → Agents → Attention** sets when an agent's report alerts you: when it needs you, finishes, both (the default) or never. Notifications other programs send show either way. An alert, or a notification another program sends, is skipped for the pane you are looking at (the focused pane, with the window active) unless **Notify while Limora is focused** is on. **Play a sound** (on) plays one chime when an agent finishes and another when it needs you; **Sound volume** (0 to 100%, default 100%) also sets the terminal bell's chime. When an agent reports and also sends its own notification within 3 seconds for the same pane, you get one, not two. Chimes for the same pane within 1.5 seconds play once; a bell still marks the pane. A notification shows the agent's state and the first sentence or two of its message, without Markdown, code or tables. Clicking a desktop notification raises the window, opens its session and dismisses the notification; a session that has since ended only raises the window.

**Settings → Agents → Permissions → Approve permission requests** (off) presses Enter in a session's pane when its agent reports that it needs permission. Enter picks the prompt's highlighted choice, which is Yes in Claude Code and Codex, so every request is approved. A tab's right-click menu has **Auto-approve permissions** (or **Stop auto-approving permissions**) to turn it on or off for that tab's focused session; that choice is kept in `state.json` and wins over the setting. A tab whose focused session differs from the setting shows why beside its name: a lightning bolt when it auto-approves with the setting off, a shield when it asks with the setting on. Enter is pressed 400 ms after the request arrives, and only if the agent is still waiting on that same request. An approved request gets no alert. Questions and sign-ins are left for you. This works only for sessions open in a tab while the window is running, and only for agents that report their status and are not turned off under Detection.

The start of the status bar names the most urgent kind across every space in a word or two: `Needs you` or `2 need you` (amber, the icon nudging every few seconds), `Failed` or `2 failed` (red, one shake), `2 new` (accent), `3 working` (green, a line running under it), or otherwise `4 idle` or `No agents` in grey, with no motion. Clicking it opens the agent that most needs you (waiting on you, or with a result you have not seen); with several, the next click goes to the next one. With none needing you, a click does nothing. Its tooltip counts them, for example `1 waiting · 3 working`. It only redraws while it moves, at most 30 times a second.

The title a program sets (Claude Code's and Codex's conversation titles) is saved with its session as `process.title`, so the sidebar and tabs keep it for sessions not open in the window and across restarts. A name you give a tab still wins.

## Plan usage

The right end of the status bar shows the plan usage of the accounts Claude Code and Codex are signed in with: for each, the 5-hour and weekly windows as stacked bars, their shares, and when the tightest resets. A model's own limit (such as Fable) joins them past 70%. Clicking it lists the accounts; clicking one shows every limit with its reset time.

- Usage is read every five minutes, on refresh, and when the popover opens on data over a minute old.
- It uses the token in `~/.claude/.credentials.json` (or `$CLAUDE_CONFIG_DIR`) and `~/.codex/auth.json` (or `$CODEX_HOME`), sent only to `api.anthropic.com` and `chatgpt.com` through `curl` with the headers on its stdin. Tokens are never saved or logged.
- A provider that is not signed in is left out. Claude Code on macOS keeps its token in the keychain, which this does not read.

## Platform notes

- The window runs on native Wayland (tested on KDE Plasma) and under X11 (XWayland), which it uses when `WAYLAND_DISPLAY` is unset.
- On a Mac it needs Apple Silicon and macOS 14 or newer. The automated tests run there; nobody has used the window by hand yet.
- On a Mac, an app opened from Finder or the Dock gets almost no environment, so Limora takes `PATH` from your login shell. The window raises its own open-file limit to 10,240 to watch folders; programs in your sessions keep the system's limit.
- A Mac cannot limit a session's memory or CPU use, and **Settings → Core** says so.
- A running coordinator keeps launching workers from the build it started with, even after a rebuild replaces the binary (on Linux). Run `lc restart` to pick up a new build.
- Native mouse reporting, drag-to-copy and real IME composition have unit or headless coverage but no automated native-window test.
- Keys follow the Kitty keyboard protocol when a program turns it on. A selection follows its rows as output scrolls and is dropped once either end leaves the screen; copy takes only what is visible. A failed resize is retried only after the window size or connection changes.
