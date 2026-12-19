<p align="right">
  <strong>English</strong> | <a href="README.ja.md">日本語</a>
</p>

# kura

`kura` organizes Git repositories under a single directory tree by host and lets you jump to any of them with an interactive fuzzy finder. It prints the target path to stdout so your shell can `cd`, open an editor, or pass it to another command.

Source repository: <https://github.com/22mb/kura>

## Install

```sh
brew install 22mb/tap/kura
```

Homebrew downloads a prebuilt binary for macOS or Linux (`amd64` / `arm64`), so you do not need a Rust toolchain, nor do you need a separate `brew tap` or `brew trust` step. `kura` is not published to crates.io.

The only runtime dependency is `git`.

### Authentication for `kura get`

`kura get` clones every host over HTTPS with plain `git clone`, delegating authentication to git's credential helper. If you use GitHub and already have `gh` installed, run this once so git reuses your `gh` credentials:

```sh
gh auth setup-git
```

## Commands

| Command | Behavior |
|---|---|
| `kura [-q\|--query <query>]` | Launch the interactive selector and print the chosen repository's absolute path. With `-q` / `--query`, pre-fill the search box; if exactly one repository matches, print its path immediately without opening the UI. |
| `kura list [-p\|--full-path]` | List repositories under the root, sorted alphabetically, one per line. Prints relative paths (`host/owner/repo`) by default, or absolute paths with `-p` / `--full-path`. |
| `kura get <spec>` | Clone the repository into the root tree and print its local path. If it is already cloned, print the existing path without running `git clone`. |
| `kura create <spec>` | Create the target directory, run `git init`, and print the path. Fails if the destination already exists. |
| `kura rm <spec>` | Remove a repository if it has no unsaved work. |
| `kura prune` | Remove local branches whose upstream is gone, along with their worktrees, after confirmation. |
| `kura root` | Print the resolved root directory. |
| `kura -h \| --help` | Show usage information. |
| `kura -V \| --version` | Show the installed version. |

### Repository `<spec>` formats

`<spec>` accepts any of these forms (an optional `.git` suffix is stripped):

- `owner/repo` — assumes `github.com` as the host
- `host/owner/repo` — explicit host (must contain `.`); nested groups such as `gitlab.com/group/sub/repo` keep their full depth
- URL or SCP syntax — `https://...`, `http://...`, `ssh://...`, `git://...`, or `git@host:owner/repo`

### When `kura rm` refuses removal

`kura rm <spec>` removes a repository without a confirmation prompt and offers no option to force removal. On success, it prints nothing and removes any owner and host directories that become empty (never the root). If the repository is missing or unsafe to remove, `kura` exits with code `2`; on refusal, it lists every reason:

- **Uncommitted changes or untracked files** — files ignored by `.gitignore` do not count and are deleted with the repository.
- **Commits that no remote has** — all local branches and a detached `HEAD` are checked against remote-tracking refs as of the last fetch, without network access, so a repository without a remote is refused once it has any commit.
- **A stash**
- **Another worktree**

### Pruning branches with `kura prune`

`kura prune` scans every repository under the root for local branches whose upstream is gone (for example, after a merged pull request's branch is deleted on the remote and `git fetch --prune` runs) and any worktrees that have them checked out. It makes no network requests, so remote state is as of the last fetch.

A branch is selected only if all of its commits exist on at least one remote, and if it is checked out in a worktree, both the branch and the worktree are selected only when that worktree:

- Is not the repository's main worktree
- Is not locked
- Has no uncommitted changes or untracked files (ignored files do not count and are deleted with the worktree)

If nothing qualifies, `kura prune` prints nothing and exits with `0`. Otherwise, it lists the matching worktrees and branches grouped by repository and asks for confirmation, removing nothing unless the answer is `y` or `yes`. Each selected worktree is removed together with its branch, and an item is skipped with an error if its branch moved after being listed.

## Shell integration

Because a child process cannot change its parent shell's working directory, `kura` writes the chosen path to stdout and leaves the rest to your shell configuration.

**fish:**

```fish
function repo
    set -l target (kura -q "$argv"); and cd $target
end

function edit-repo
    set -l target (kura -q "$argv"); and $EDITOR $target
end
```

**zsh / bash:**

```sh
repo() {
    local target
    target=$(kura -q "$*") && cd "$target"
}

edit-repo() {
    local target
    target=$(kura -q "$*") && "$EDITOR" "$target"
}
```

Storing the output in a variable before calling `cd` is important: writing `cd (kura)` directly would execute a bare `cd` with no arguments whenever you cancel the selector (since stdout is empty), sending you to your home directory.

## Selector keybindings

| Key | Action |
|---|---|
| `Enter` | Confirm the highlighted repository |
| `Esc` / `Ctrl-C` | Cancel without printing a path |
| `↑` / `↓` / `Ctrl-P` / `Ctrl-N` / `Ctrl-K` / `Ctrl-J` | Move selection up or down |
| `←` / `→` / `Ctrl-B` / `Ctrl-F` | Move the query cursor left or right |
| `Home` / `End` / `Ctrl-A` / `Ctrl-E` | Jump to the start or end of the query |
| `Backspace` | Delete the character before the cursor |
| `Del` / `Ctrl-D` | Delete the character under the cursor |
| `Ctrl-U` | Clear everything before the cursor |
| `Ctrl-W` | Delete the word before the cursor |

## Root directory

The root directory is determined in this order:

1. `KURA_ROOT` environment variable (if set and non-empty)
2. `git config kura.root`
3. `~/kura`

Repositories are laid out as `<root>/<host>/<owner>/<repo>` (preserving deeper subgroup paths when present).

If you already maintain a `ghq` directory tree, point `kura` at it to share the same repositories:

```sh
git config --global kura.root ~/ghq
```

## Exit codes

| Code | Meaning |
|---|---|
| `0` | Success |
| `1` | Cancelled in the selector, no match selected, no repositories found under the root, or `kura prune` confirmation declined |
| `2` | Error (invalid arguments, git failure, unresolved home directory, etc.) |

## Development

CI runs the following checks on pull requests and `main` pushes:

```sh
cargo clippy --all-targets -- -D warnings
cargo fmt --check
cargo test
```

To build and install from a local checkout into `~/.cargo/bin`:

```sh
cargo install --path .
```

## Acknowledgements

`kura` draws inspiration from [ghq](https://github.com/x-motemen/ghq) for its host-based directory layout and [fzf](https://github.com/junegunn/fzf) for its inline fuzzy-search workflow.

## License

MIT
