#!/usr/bin/env bash
set -euo pipefail
base="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
bin="$base/bin/tmux-pluck"

# TPM hides stderr, so every problem must reach the status line.
say() { tmux display-message "Pluck · $1"; }

# A copy through OSC 52 can crash the tmux server before 3.4, with all sessions.
version="$(tmux display-message -p '#{version}')"
if [[ "$version" =~ ^(next-)?([0-9]+)\.([0-9]+) ]] &&
    ((BASH_REMATCH[2] * 100 + BASH_REMATCH[3] < 304)); then
    say "tmux 3.4 or later is necessary. This server is $version."
    exit 1
fi

key="$(tmux show-option -gqv @pluck-key)"
key=${key:-p}
if [[ ! "$key" =~ ^[[:alnum:]_+.-]+$ || "$key" == -* ]]; then
    say 'Invalid @pluck-key. Try p, Space, or C-f.'
    exit 1
fi

# The tmux server often starts without the PATH of a login shell.
PATH="$PATH:${CARGO_HOME:-$HOME/.cargo}/bin:$HOME/.cargo/bin:$HOME/.local/share/cargo/bin"
export PATH
if ! make -s -C "$base" all >/dev/null; then
    say "Build failed. Run 'make -C $base' for details."
    # A failed update must not take away a build that works.
    [[ -x "$bin" ]] || exit 1
fi

# run-shell expands formats and then starts a shell. Quote for both.
printf -v cli '%q' "$bin"
tmux set-option -g @pluck-cli "$cli"

# Bind the new key before the old one goes. The user or a different plugin
# may own the old key by now, so remove only our own binding.
old="$(tmux show-option -gqv @pluck-bound-key)"
tmux bind-key -T prefix -N 'Pick text on the screen' "$key" \
    run-shell -b "#{@pluck-cli} start --client '#{client_tty}' --pane '#{pane_id}'"
if [[ -n "$old" && "$old" != "$key" ]]; then
    binding="$(tmux list-keys -T prefix -- "$old" 2>/dev/null || true)"
    if [[ "$binding" == *'@pluck-cli} start --client'* ]]; then
        tmux unbind-key -T prefix -- "$old"
    fi
fi
tmux set-option -g @pluck-bound-key "$key"
