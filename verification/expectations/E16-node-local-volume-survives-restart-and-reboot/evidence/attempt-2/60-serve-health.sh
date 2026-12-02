cd /srv/vm/e16-capture/attempt-2
date -u +%FT%TZ; echo "serve-2 started: $(cat 53-serve-2-post-reboot.start)"
echo "fail-stop/mismatch lines: $(grep -a -c -E "fail-stop|postcondition mismatch|bounded recovery|RecoveryDeadline" 53-serve-2-post-reboot.out)"
echo "serve still running:"; pgrep -af "overdrive serve" | grep -v "bash -c" | cut -c1-120
