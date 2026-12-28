# tmux-pluck

Put a hint letter next to each URL, path, hash, and kernel trace entry in the current tmux pane.
Press the letter to copy that text.

- The hints appear in place. The pane keeps its colors, and the rest of the text becomes dim.
- A copy reaches the clipboard of your terminal through OSC 52, also over SSH.
- The hints work in copy mode, across soft-wrapped lines, and next to wide characters such as Chinese.

This project is a fork of [tmux-open-hints](https://github.com/yayoi111/tmux-open-hints) by yayoi111.

## Install

You need:

- tmux 3.4 or later. The plugin does not load in older versions, because a copy can crash them
- Rust 1.85 or later, and `make`
- a terminal that accepts OSC 52, and `set -g set-clipboard on` in `tmux.conf`

With [TPM](https://github.com/tmux-plugins/tpm), add this line to `tmux.conf`, then press `prefix I`:

```tmux
set -g @plugin 'cccheng/tmux-pluck'
```

Without TPM, clone the repository, then add this line with your path:

```tmux
run-shell /path/to/tmux-pluck/pluck.tmux
```

The plugin builds its binary on the first load, and again when the source changes.
The build uses the versions in `Cargo.lock`. The plugin never downloads a prebuilt binary.

## Keys

`prefix p` shows the hints. This replaces the tmux binding for `previous-window`.
To use a different key, set `@pluck-key`.

After `prefix p`:

| Key | Action |
|---|---|
| hint | Copy the text |
| Shift + hint | Paste the text into the pane, without Enter |
| `;` then hint | Open the file or the directory |
| `Tab` | Start or stop the selection of more than one hint |
| `Enter` | Copy the selected texts, one on each line |
| `Space` | Paste the selected texts, with a space between them |
| `Backspace` | Remove the last typed letter |
| `Esc` | Cancel |

The hints disappear 20 seconds after the last key.
If a text is on the screen more than once, all its places show the same hint.

`;` opens a file in `$EDITOR` in a new window.
If the text has a line and a column, Neovim, Vim, nano, and Helix go to that position.
Vi and Emacs go to the line only, and other editors only open the file.

If the shell of the pane waits for input, `;` types `cd` and the directory, without Enter.
In all other cases, `;` opens a new window in that directory. Examples are a running program, a script, and a shell inside another shell.

If the text is not an existing file or directory, `;` copies it.

## Patterns

If two patterns match the same text, the first one in this table wins.

| Name | Matches |
|---|---|
| your names | Your own patterns, in alphabetical order |
| `url` | URLs and OSC 8 links |
| `kernel` | `func+0x1a/0x2b0` in a kernel call trace, ready for `scripts/faddr2line` |
| `git` | Paths and branches in `git status`, and paths in `git diff` without the `a/` or `b/` |
| `path` | Paths, with an optional `:line:column`. A name without a slash must be the name of a file, or have an extension and a line number |
| `id` | UUIDs, IPv4 addresses, hashes, hex numbers, and numbers of 4 or more digits |

Add a pattern with a [Rust regular expression](https://docs.rs/regex/latest/regex/#syntax).
If the expression has a group with the name `match`, the hint takes only that group:

```tmux
set -g @pluck-pattern-ticket '[A-Z]+-[0-9]+'
set -g @pluck-pattern-commit 'commit (?<match>[0-9a-f]+)'
```

If your pattern matches a part of a URL, that URL gets no hint of its own.

## Options

Set the options before the line that starts TPM or the plugin.

| Option | Default |
|---|---|
| `@pluck-key` | `p` |
| `@pluck-hint-style` | `fg=black,bg=yellow,bold` |
| `@pluck-match-style` | `underscore` |
| `@pluck-selected-style` | `fg=black,bg=green,bold` |
| `@pluck-dim-style` | `dim` |

The styles use the tmux syntax: `fg=`, `bg=`, and `us=` with a color, and attributes such as `bold` and `italics`.
A color is a name such as `red` or `brightred`, `colour0` to `colour255`, `#rrggbb`, or `default`. `terminal` means the same as `default`.
To keep the other text as it is, set `@pluck-dim-style` to `default`.

## More key bindings

`#{@pluck-cli}` is the command of the plugin.
`--patterns` limits the hints to some patterns.
`--action` replaces the copy with a shell command, which gets the text on its standard input:

```tmux
bind u run-shell -b "#{@pluck-cli} start --patterns url"
bind k run-shell -b "#{@pluck-cli} start --patterns kernel --action 'cat >> ~/trace.txt'"
```

## Development

```sh
make        # build bin/tmux-pluck
make test   # unit tests, and the real popup in a separate tmux server
make check  # format, clippy, shellcheck
```

## License

[MIT](LICENSE)
