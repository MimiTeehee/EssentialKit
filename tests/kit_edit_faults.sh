#!/usr/bin/env bash
# Saves an edited kit again and again. Each time another call to the system fails, or the
# process ends there. The kit must then be the old one or the new one, as a whole.
# Usage: tests/kit_edit_faults.sh     Needs: Linux, strace
set -uo pipefail
cd "$(dirname "$0")/.."
binary=$PWD/$(cargo test --no-run --test kit_edit 2>&1 | sed -n 's/.*(\(target[^)]*\)).*/\1/p')
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
workers=4

# Runs one stage of the test `stage` in a folder, maybe under strace.
stage() {
    local dir=$1 name=$2
    shift 2
    RUMBLE_STAGE_DIR=$dir RUMBLE_STAGE=$name timeout 60 "$@" \
        "$binary" --ignored --exact stage --nocapture --test-threads=1 2>&1
}
fresh() { rm -rf "$1/at" && cp -a "$1/start" "$1/at"; }

# Which calls of a save to break, by name and number.
prepare() {
    local dir=$1
    mkdir -p "$dir/at"
    stage "$dir/at" prepare >/dev/null && cp -a "$dir/at" "$dir/start"
    stage "$dir/at" save >"$dir/log" || return 1
    grep -q SAVED "$dir/log" && mv "$dir/at/packs" "$dir/after"
}

# Breaks one call, and says so if the kit is damaged then, or can't be saved later.
try() {
    local dir=$1 calls=$2 fault=$3 number=$4 what log='' later='' state
    what="$calls $number $fault"
    bad() {
        echo "BAD $what: $1"
        diff -rq "$dir/at/packs" "$dir/start/packs" | head -3
        echo "or else:"
        diff -rq "$dir/at/packs" "$dir/after" | head -3
        grep -a "SAVED\|FAILED\|NOTED\|RECOVERED\|NOTHING\|panicked" <<<"$log$later" | cut -c1-300
    }
    fresh "$dir"
    log=$(stage "$dir/at" save strace -f -qq -o /dev/null -e trace="$calls" \
        -e inject="$calls:$fault:when=$number")
    # Without a crash, the kit has to be whole right away, unless RUMBLE says that it isn't.
    if [[ $fault == error=* ]] && ! grep -q "could not be put back" <<<"$log"; then
        state=$(state_of "$dir")
        case $state in
            old) grep -q "SAVED" <<<"$log" && bad "it says saved, but the kit is the old one" ;;
            new) grep -q "SAVED" <<<"$log" || bad "it says failed, but the kit is the new one" ;;
            *) bad "neither the old kit nor the new one" ;;
        esac
    fi
    later=$(stage "$dir/at" after)
    if [ "$(state_of "$dir")" != new ] || ! grep -q "SAVED AGAIN\|NOTHING TO SAVE" <<<"$later"; then
        bad "the project and the kit don't fit later"
    elif grep -q "not there any more\|could not be put back" <<<"$later"; then
        bad "the user is told of a problem that isn't one"
    fi
    grep -q "SAVED AGAIN" <<<"$later" && echo old >>"$dir/count" || echo new >>"$dir/count"
    return 0
}
files() { (cd "$1" && find . -type f -not -path './~rumble-save-*' -print0 | sort -z | xargs -0 sha256sum); }
# A temporary folder or an empty old folder that could not be deleted loses nothing.
state_of() {
    local packs=$1/at/packs
    if diff -r -x '~rumble-save-*' "$packs" "$1/start/packs" >/dev/null 2>&1; then echo old
    elif [ "$(files "$packs")" = "$(files "$1/after")" ] &&
        ! diff -rq "$packs" "$1/after" | grep -q "^Only in $1/after"; then echo new
    else echo damaged; fi
}

for worker in $(seq $workers); do prepare "$work/$worker" & done
wait
cat "$work/1/log" | grep -a "FAILED\|panicked"
[ -d "$work/1/after" ] || { echo "The save doesn't work without faults either."; exit 1; }

faults=()
fresh "$work/1"
stage "$work/1/at" save strace -f -qq -o "$work/calls" \
    -e trace=rename,renameat,renameat2,unlink,unlinkat,rmdir,mkdir,mkdirat,fsync,copy_file_range >/dev/null
for calls in rename,renameat,renameat2 unlink,unlinkat,rmdir mkdir,mkdirat fsync copy_file_range; do
    count=$(grep -cE " (${calls//,/|})\(" "$work/calls")
    echo "$count calls of $calls"
    for number in $(seq "$count"); do
        faults+=("$calls error=EIO $number" "$calls signal=KILL $number")
    done
    # From one call on, everything fails: also what would put the kit back.
    for number in $(seq 1 7 "$count"); do faults+=("$calls error=ENOSPC $number+"); done
done

echo "${#faults[@]} saves"
for worker in $(seq $workers); do
    for ((at = worker - 1; at < ${#faults[@]}; at += workers)); do
        # shellcheck disable=SC2086
        try "$work/$worker" ${faults[at]}
    done >"$work/$worker/result" &
done
wait
cat "$work"/*/result
echo "$(cat "$work"/*/count | grep -c old) times the old kit, $(cat "$work"/*/count | grep -c new) times the new one"
! grep -q BAD "$work"/*/result
