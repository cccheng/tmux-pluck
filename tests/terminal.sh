#!/usr/bin/env bash
# Drive the real popup through a tmux client that runs inside another tmux.
# The outer server stands in for the terminal of the user: text that arrives
# in its buffer was sent through OSC 52. No existing tmux server is used.
set -euo pipefail
cd "$(dirname "$0")/.."
unset TMUX TMUX_PANE DISPLAY WAYLAND_DISPLAY EDITOR VISUAL
export TERM=xterm-256color SHELL=/bin/sh
work=$(mktemp -d)
work=$(cd "$work" && pwd -P)
inner() { tmux -S "$work/inside" -f /dev/null "$@"; }
outer() { tmux -S "$work/outside" -f /dev/null "$@"; }
cleanup() {
    outer kill-server 2>/dev/null || true
    inner kill-server 2>/dev/null || true
    rm -rf -- "$work"
}
trap cleanup EXIT

fail() {
    echo "FAILED at lines ${BASH_LINENO[*]}: $*" >&2
    outer capture-pane -t terminal -p >&2 || true
    exit 1
}
wait_for() {
    for ((i = 0; i < 80; i++)); do
        if "$@"; then return 0; fi
        sleep .05
    done
    fail "timed out: $*"
}
screen() { outer capture-pane -t terminal -p; }
visible() { grep -Fq -- "$1" <<< "$(screen)"; }
hidden() { ! visible "$1"; }
clipboard() { [[ $(outer show-buffer 2>/dev/null || true) == "$1" ]]; }
prefix_active() { [[ $(inner display-message -p '#{client_key_table}') == prefix ]]; }
window_is() { [[ $(inner display-message -p '#{window_name}') == "$1" ]]; }
file_is() { [[ -f $1 && $(cat "$1") == "$2" ]]; }

# "start" returns after the popup is gone, and both are children of the server.
closed() { ! pgrep -P "$(inner display-message -p '#{pid}')" -x tmux-pluck >/dev/null; }

# Open the hints with prefix and a key, and wait for the given badge.
hints() {
    wait_for closed
    outer send-keys -t terminal C-b
    wait_for prefix_active
    outer send-keys -t terminal "${2:-p}"
    wait_for visible "$1"
}
press() { outer send-keys -t terminal "$@"; }
window() {
    inner new-window -c "$work" -n "$1" "$2"
    wait_for window_is "$1"
}

inner new-session -d -x 90 -y 22 -s check -n first "printf 'Left pane\n'; sleep 300"
inner set-option -g automatic-rename off
inner set-option -g allow-rename off
inner set-option -g display-time 400
inner set-option -s escape-time 20
inner split-window -h -l 56 "printf '  Docs     (https://example.org/docs).\n  File     src/main.rs:42:7\n'; sleep 300"
inner run-shell "$PWD/pluck.tmux"
outer new-session -d -x 90 -y 23 -s terminal \
    env -u TMUX -u TMUX_PANE tmux -S "$work/inside" attach -t check
outer set-option -s set-clipboard on
wait_for visible 'https://example.org/docs'

# A hint copies to the terminal of the client, and the popup goes away.
hints 'https://example.org/docs). a'
visible 'Left pane' || fail 'the popup covers another pane'
visible 's src/main.rs:42:7' || fail 'no badge at the path'
press a
wait_for clipboard 'https://example.org/docs'
wait_for visible 'Pluck · Copied'
wait_for hidden 'Pluck · Copied'
hints 's src/main.rs:42:7'
press s
wait_for clipboard 'src/main.rs:42:7'
# A wrong key keeps the hints, and Escape closes them.
hints 's src/main.rs:42:7'
press 9
press Escape
wait_for hidden 's src/main.rs:42:7'
clipboard 'src/main.rs:42:7' || fail 'Escape copied'
echo 'ok: copy, message, cancel'

# The hints stay correct when the status line is at the top.
inner set-option -g status-position top
hints 's src/main.rs:42:7'
[[ $(grep -c 'src/main.rs:42:7' <<< "$(screen)") == 1 ]] || fail 'the popup is not over the pane'
press Escape
wait_for hidden 's src/main.rs:42:7'
inner set-option -g status-position bottom
echo 'ok: status line at the top'

# Wide text, line drawing, colors, and a kernel trace.
cat > "$work/mixed.sh" <<'SH'
printf 'first abc1234def\n'
printf '中文路徑 docs/測試/readme.md 後面 192.168.10.20 文字\n'
printf '\033(0lqqk\033(B box/file.c:3\n'
printf '\033[31mred\033[0m plain\n'
printf ' ? __schedule+0x2d8/0x870\n'
printf 'ends with; semi;colon https://example.org/x?a;b\n'
sleep 300
SH
window mixed "sh $work/mixed.sh"
wait_for visible 'semi;colon'
hints 'firstqabc1234def'
visible '中文路徑ddocs/測試/readme.md 後面w192.168.10.20 文字' || fail 'wide text moved'
visible '┌──┐fbox/file.c:3' || fail 'line drawing changed'
visible ' ?s__schedule+0x2d8/0x870' || fail 'no badge at the kernel trace'
styled=$(outer capture-pane -t terminal -ep)
grep -q $'\033\\[2mfirst' <<< "$styled" || fail 'text outside the targets is not dim'
grep -Eq $'\033\\[[0-9;]*31[0-9;]*mred' <<< "$styled" || fail 'the red text lost its color'
press d
wait_for clipboard 'docs/測試/readme.md'
hints 'firstqabc1234def'
press s
wait_for clipboard '__schedule+0x2d8/0x870'
# Rows that fill the pane, and a wide character that does not fit in the last column.
cat > "$work/full.sh" <<'SH'
printf '%089dX\n' 0 | tr 0 -
printf '%089d中文 src/w.c\n' 0 | tr 0 -
sleep 300
SH
window full "sh $work/full.sh"
wait_for visible 'src/w.c'
hints '中文asrc/w.c'
visible '--X' || fail 'the last column of a full row is blank'
press a
wait_for clipboard 'src/w.c'
wait_for closed
inner select-window -t mixed
echo 'ok: wide text, line drawing, colors, kernel trace, full rows'

# Tab selects more than one target. Enter copies them on separate lines.
hints 'firstqabc1234def'
press Tab
wait_for visible ' MULTI 0'
press q
wait_for visible ' MULTI 1'
press w a
wait_for visible ' MULTI 3'
press w
wait_for visible ' MULTI 2'
press Enter
wait_for clipboard $'abc1234def\nhttps://example.org/x?a;b'
wait_for visible 'Copied 2 items'
echo 'ok: multiple targets'

# A final semicolon is a command separator for tmux unless it is escaped.
inner set-option -g @pluck-pattern-tail 'semi[;]'
hints 'with;asemi;colon'
press a
wait_for clipboard 'semi;'
inner set-option -gu @pluck-pattern-tail
echo 'ok: final semicolon'

# Shift pastes into the pane, and never presses Enter.
window typing "echo 'see src/a.c and src/b.c'; stty -echo; cat > $work/typed"
wait_for visible 'see src/a.c'
hints 'seeasrc/a.c'
press A
wait_for hidden 'seeasrc/a.c'
hints 'seeasrc/a.c'
press Tab a s Space
wait_for hidden 'seeasrc/a.c'
sleep .2
file_is "$work/typed" '' || fail 'the paste pressed Enter'
press Enter
wait_for file_is "$work/typed" 'src/a.csrc/a.c src/b.c'
[[ -z $(inner list-buffers -F '#{buffer_name}' | sed -n '/^pluck-/p') ]] || fail 'a paste buffer is left'
echo 'ok: paste'

# Open: a file in the editor, a directory with cd, and other text as a copy.
mkdir -p "$work/my editors" "$work/dir with 'quote" "$work/src"
echo 'x' > "$work/src/main.rs"
cat > "$work/my editors/nvim" <<'SH'
#!/bin/sh
printf '%s\n' "$PWD" "$@" > "$TEST_EDITOR_LOG"
SH
chmod +x "$work/my editors/nvim"
ln -s "$work/dir with 'quote" "$work/link"
inner set-environment -g TEST_EDITOR_LOG "$work/argv"
inner set-environment -g EDITOR "$work/my editors/nvim"
inner set-environment -g PS1 '$ '
window open 'exec bash --norc -i'
press "echo src/main.rs:42:7 ./link gone/file.c 10.0.0.1" Enter
wait_for visible '10.0.0.1'
wait_for visible '$ echo'
press "clear; echo open: src/main.rs:42:7 ./link gone/file.c 10.0.0.1 | tr a a" Enter
wait_for hidden 'tr a a'
hints 'open:asrc/main.rs:42:7'
press '\;'
wait_for visible ' OPEN'
press a
wait_for file_is "$work/argv" "$work"$'\n+call cursor(42,7)\n--\n'"$work/src/main.rs"
hints 'open:asrc/main.rs:42:7'
press '\;' s
wait_for visible "cd '$work/link'"
sleep .2
directory_is() { [[ $(inner display-message -p '#{pane_current_path}') == "$1" ]]; }
directory_is "$work" || fail 'cd ran without Enter'
press Enter 'pwd > pwd.txt' Enter
wait_for file_is "$work/link/pwd.txt" "$work/link"
press "cd ..; clear; echo open: gone/file.c 10.0.0.1 | tr a a" Enter
wait_for hidden 'tr a a'
hints 'open:agone/file.c'
press '\;' a
wait_for clipboard 'gone/file.c'
wait_for visible 'No such file. Copied instead.'
# At a continuation prompt, the first half of the command must not run.
press 'clear; echo go: ./link' Enter
wait_for hidden 'clear'
press "echo half > $work/half; echo \\" Enter
continues() { grep -qx '>' <<< "$(screen)"; }
wait_for continues
hints 'go:a./link'
press '\;' a
wait_for visible "cd '$work/link'"
sleep .2
[[ ! -e $work/half ]] || fail 'cd ran a half-typed command'
press C-c
# Another program than a shell must not receive cd.
window busy "echo 'other ./link'; exec cat > $work/busy"
wait_for visible 'other ./link'
before=$(inner list-windows -t check -F x | wc -l)
hints 'othera./link'
press '\;' a
more_windows() { [[ $(inner list-windows -t check -F x | wc -l) -gt $before ]]; }
wait_for more_windows
wait_for directory_is "$work/dir with 'quote"
file_is "$work/busy" '' || fail 'cd went to a program that is not a shell'
# The same for a program that replaces the shell while the hints are open.
window swap 'exec bash --norc -i'
pane=$(inner display-message -p '#{pane_id}')
program_is() { [[ $(inner display-message -p -t "$pane" '#{pane_current_command}') == "$1" ]]; }
wait_for visible '$'
press "clear; echo then: ./link; sleep 1; exec cat > $work/swap" Enter
wait_for hidden 'clear'
hints 'then:a./link'
wait_for program_is cat
before=$(inner list-windows -t check -F x | wc -l)
press '\;' a
wait_for more_windows
sleep .2
file_is "$work/swap" '' || fail 'cd went to the program that replaced the shell'
# And for a shell script that reads its input.
window script "exec bash -c 'echo ask: ./link; read -r line; echo \"got \$line\" > $work/line; sleep 300'"
wait_for visible 'ask: ./link'
before=$(inner list-windows -t check -F x | wc -l)
hints 'ask:a./link'
press '\;' a
wait_for more_windows
sleep .2
[[ ! -e $work/line ]] || fail 'cd went to a shell script'
# A script that reads single keys has the same terminal mode as a prompt.
for keys in -e -n1; do
    window ask "exec bash -c 'echo ask: ./link; read -r $keys line; echo \"got \$line\" > $work/line; sleep 300'"
    wait_for visible 'ask: ./link'
    before=$(inner list-windows -t check -F x | wc -l)
    hints 'ask:a./link'
    press '\;' a
    wait_for more_windows
    sleep .2
    [[ ! -e $work/line ]] || fail 'cd answered the question of a script'
done
echo 'ok: open'

# Custom patterns come first. The options select patterns and an action.
inner set-option -g @pluck-pattern-ticket '(?<match>[A-Z]+-[0-9]+)(?:%Y|#H|:)'
inner bind-key -T prefix u run-shell -b "#{@pluck-cli} start --patterns url"
inner bind-key -T prefix t run-shell -b \
    "#{@pluck-cli} start --patterns ticket --action 'cat > $work/action; exit 0;'"
window custom "echo 'fix ABC-12345: https://example.org/t 1.2.3.4'; exec sleep 300"
wait_for visible 'ABC-12345'
hints 'fixaABC-12345:shttps'
press Escape
wait_for visible 'fix ABC-12345: https://example.org/t 1.2.3.4'
hints 'fix ABC-12345:ahttps://example.org/t 1.2.3.4' u
press a
wait_for clipboard 'https://example.org/t'
hints 'fixaABC-12345: https://example.org/t 1.2.3.4' t
press a
wait_for file_is "$work/action" 'ABC-12345'
clipboard 'https://example.org/t' || fail 'a custom action also copied'
inner set-option -g @pluck-pattern-ticket '('
outer send-keys -t terminal C-b p
wait_for visible 'Pluck · '
visible '@pluck-pattern-ticket' || fail 'the error does not name the option'
inner set-option -gu @pluck-pattern-ticket
echo 'ok: custom patterns and actions'

# The hint copies what the user saw, even when the output moves on.
window stream "echo 'saw src/then.c'; read -r _; seq 100; echo 'now src/now.c'; exec sleep 300"
wait_for visible 'saw src/then.c'
pane=$(inner display-message -p '#{pane_id}')
hints 'sawasrc/then.c'
inner send-keys -t "$pane" Enter
new_output() { grep -Fq 'now src/now.c' <<< "$(inner capture-pane -t "$pane" -p)"; }
wait_for new_output
press a
wait_for clipboard 'src/then.c'
# Copy mode shows older lines. Its scroll position must not change.
inner copy-mode -t "$pane"
inner send-keys -t "$pane" -X history-top
wait_for visible 'saw src/then.c'
position=$(inner display-message -p '#{scroll_position}')
hints 'sawasrc/then.c'
press a
wait_for clipboard 'src/then.c'
wait_for closed
[[ $(inner display-message -p '#{scroll_position}') == "$position" ]] || fail 'copy mode moved'
inner send-keys -t "$pane" -X cancel
echo 'ok: changed output and copy mode'

# A reload keeps a foreign binding and retires only our own old key.
inner set-option -g @pluck-key H
inner run-shell "$PWD/pluck.tmux"
[[ -z $(inner list-keys -T prefix p 2>/dev/null || true) ]] || fail 'the old key is still bound'
hints 'nowasrc/now.c' H
press Escape
inner bind-key -T prefix H display-message foreign
inner set-option -g @pluck-key p
inner run-shell "$PWD/pluck.tmux"
grep -q foreign <<< "$(inner list-keys -T prefix H)" || fail 'a foreign binding is gone'

# The plugin does not load in a tmux that a copy can crash.
mkdir "$work/old"
cat > "$work/old/tmux" <<SH
#!/bin/sh
case "\$*" in *'#{version}'*) echo 3.3a ;; *) exec '$(command -v tmux)' "\$@" ;; esac
SH
chmod +x "$work/old/tmux"
inner unbind-key -T prefix p
if TMUX="$work/inside,0,0" PATH="$work/old:$PATH" ./pluck.tmux; then fail 'loaded in tmux 3.3a'; fi
[[ -z $(inner list-keys -T prefix p 2>/dev/null || true) ]] || fail 'bound a key in tmux 3.3a'
echo 'ok: key changes, old tmux'
