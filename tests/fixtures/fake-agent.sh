#!/bin/sh
# A stand-in coding agent that reports its state through OSC 7501, for tests
# and for trying the status UI by hand. One turn: working, blocked on a
# permission, working, done. Usage: fake-agent.sh [seconds per step]
step=${1:-1}
report() { printf '\033]7501;%s\033\\' "$1"; }

# Feature detection: a supporting terminal answers with exactly 80 bytes.
saved=$(stty -g)
stty raw -echo min 0 time 10
printf '\033]7501;?\033\\'
reply=$(dd bs=1 count=80 2>/dev/null)
stty "$saved"
case $reply in
*'7501;?'*) printf 'status: supported\r\n' ;;
*)
    printf 'status: unsupported\r\n'
    exit 1
    ;;
esac

report 'state=idle:app=fake-agent'
sleep "$step"
report 'state=working:app=fake-agent:progress=30'
printf 'working\r\n'
sleep "$step"
# "Run the test suite?"
report 'state=blocked:kind=permission:app=fake-agent:msg=UnVuIHRoZSB0ZXN0IHN1aXRlPw'
printf 'blocked\r\n'
sleep "$step"
report 'state=working:app=fake-agent'
sleep "$step"
# "Wrote 3 files"
report 'state=done:app=fake-agent:msg=V3JvdGUgMyBmaWxlcw'
printf 'done\r\n'
