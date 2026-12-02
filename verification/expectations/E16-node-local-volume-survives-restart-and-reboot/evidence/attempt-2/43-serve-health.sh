cd /srv/vm/e16-capture/attempt-2
echo "serve log lines: $(wc -l < 03-serve-1.out)"; date -u +%FT%TZ
echo "== fail-stop / mismatch / recovery lines in serve log (expect none)"; grep -a -c -E "fail-stop|postcondition mismatch|bounded recovery|RecoveryDeadline" 03-serve-1.out
echo "== serve started: $(cat 03-serve-1.start)"
