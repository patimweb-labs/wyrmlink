#!/usr/bin/env bash
# Plays a round between separate computers that exist only inside this script:
# host, guest and relay each get a network of their own. The network of the real
# machine is not touched. Needs Linux with iproute2, python3 and tcpdump.
set -euo pipefail
if [[ ${1:-} != innen ]]; then
    cd "$(dirname "$0")/.."
    cargo build --workspace --locked
    bin=$(cargo metadata --no-deps --format-version 1 | python3 -Ic 'import json,sys;print(json.load(sys.stdin)["target_directory"])')/debug
    before=$(ip route show table all | sha256sum)
    unshare -Urnm --kill-child --pid --fork --mount-proc bash "$0" innen "$bin"
    [[ $before == "$(ip route show table all | sha256sum)" ]] || { echo "Netz des Rechners verändert"; exit 1; }
    exit
fi
bin=$2
# The names of the networks live in /run, and often the DNS settings as well.
dns=$(readlink -f /etc/resolv.conf); servers=$(cat "$dns")
mount -t tmpfs t /run
[[ $dns != /run/* ]] || { mkdir -p "${dns%/*}"; echo "$servers" >"$dns"; }
d=/run/runde; mkdir -p $d; cd $d
ok() { echo "ok   $*"; }
bad() { echo "FEHL $*"; tail -n 5 "$d"/*.log; exit 1; }
net() { # NAME NUMBER: its own network, connected with the relay only
    ip netns add "$1"
    ip link add "zu$1" netns relay type veth peer name netz netns "$1"
    ip -n relay addr add "192.0.2.$(($2 * 4 + 1))/30" dev "zu$1"
    ip -n relay link set "zu$1" up
    ip -n "$1" addr add "192.0.2.$(($2 * 4 + 2))/30" dev netz
    ip -n "$1" link set netz up
    ip -n "$1" link set lo up
}
ip netns add relay; ip -n relay link set lo up
net host 1; net gast 2
# The home network of the host with a printer that nobody else may reach.
ip -n host link add heim type dummy
ip -n host addr add 192.168.50.5/24 dev heim
ip -n host link set heim up

"$bin/wyrmlink-relay" testzertifikat $d
read -r hk hp < <("$bin/wyrmlink-node" schluessel)
read -r gk gp < <("$bin/wyrmlink-node" schluessel)
read -r fk fp < <("$bin/wyrmlink-node" schluessel)
t0=$(printf 'a1%.0s' {1..32}); t1=$(printf 'b2%.0s' {1..32})
echo "[{\"ticket\":\"$t0\",\"room\":1,\"seat\":0},{\"ticket\":\"$t1\",\"room\":1,\"seat\":1}]" >berechtigungen.json
open='[{"protocol":"tcp","port":25565},{"protocol":"udp","port":7777}]'
round() { # FILE RELAY TICKET KEY SEAT ADDRESS PEERSEAT PEERKEY PEERADDRESS
    cat >"$1.json" <<J
{"relay":"$2","name":"relay.test","certificate":"$d/zertifikat.pem","ticket":"$3","key":"$4","adapter":"wyrm0",
"seat":$5,"address":"$6","open":$open,"peers":[{"seat":$7,"key":"$8","address":"$9"}]}
J
}
round host 192.0.2.5:8443 $t0 "$hk" 0 10.77.0.1 1 "$gp" 10.77.0.2
round gast 192.0.2.9:8443 $t1 "$gk" 1 10.77.0.2 0 "$hp" 10.77.0.1
round fremd 192.0.2.9:8443 $t1 "$fk" 1 10.77.0.2 0 "$hp" 10.77.0.1
# New IPv6 addresses are checked for a moment first, and their routes come after
# that. A comparison needs both done.
settled() {
    local up
    for _ in {1..50}; do
        up=$(ip -n "$1" -br link show up | grep -vc ^lo)
        [[ -z $(ip -n "$1" -6 addr show tentative) &&
            $(ip -n "$1" -6 addr | grep -c 'inet6 fe80') == "$up" &&
            $(ip -n "$1" -6 route show table local | grep -c '^local fe80') == "$up" ]] && return
        sleep .1
    done
    bad "Netz $1 kommt nicht zur Ruhe"
}
state() { settled "$1"; ip -n "$1" route show table all; ip -n "$1" -br link; ip -n "$1" rule; }
state host >host.vorher; state gast >gast.vorher; sha256sum /etc/resolv.conf >dns.vorher

WYRMLINK_ADRESSE=0.0.0.0:8443 WYRMLINK_ZERTIFIKAT=$d/zertifikat.pem WYRMLINK_SCHLUESSEL=$d/zertifikat.key \
    WYRMLINK_BERECHTIGUNGEN=$d/berechtigungen.json ip netns exec relay "$bin/wyrmlink-relay" start >relay.log 2>&1 &
relay=$!
ip netns exec relay tcpdump -Z root -U -i any -w relay.pcap udp >tcpdump.log 2>&1 &
dump=$!
join() { # NETWORK FILE
    ip netns exec "$1" "$bin/wyrmlink-node" start "$d/$2.json" >"$2.log" 2>&1 &
    pid=$!
    for _ in {1..50}; do grep -q ^bereit "$2.log" && return; sleep .1; done
    bad "$2 startet nicht"
}
sleep .5
cat >spiel.py <<'P'
import socket, socketserver, sys, threading, time
TEXT = b'GEHEIMER-DRACHENHORT-'
def server():
    class T(socketserver.BaseRequestHandler):
        def handle(self):
            while d := self.request.recv(65536): self.request.sendall(d)
    class S(socketserver.ThreadingTCPServer): allow_reuse_address = daemon_threads = True
    for a, p in [('0.0.0.0', 25565), ('0.0.0.0', 22), ('192.168.50.5', 9100)]:
        threading.Thread(target=S((a, p), T).serve_forever, daemon=True).start()
    u = socket.socket(socket.AF_INET, socket.SOCK_DGRAM); u.bind(('0.0.0.0', 7777))
    while True: d, a = u.recvfrom(65536); u.sendto(d, a)
def tcp(host, port, n):
    s = socket.create_connection((host, port), 3); s.settimeout(5)
    data = (TEXT * (n // len(TEXT) + 1))[:n]
    threading.Thread(target=s.sendall, args=(data,), daemon=True).start()
    got = b''
    while len(got) < n:
        d = s.recv(65536)
        if not d: break
        got += d
    assert got == data; print('gleich', n)
def udp(host, port, n, hz):
    s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM); s.connect((host, port)); s.settimeout(1)
    # The first one starts the encryption.
    s.send(b'start')
    try: s.recv(99)
    except TimeoutError: sys.exit('keine Antwort')
    times = []
    for i in range(n):
        d = b'%06d' % i + TEXT * 8; t = time.perf_counter(); s.send(d)
        try:
            while s.recv(2000) != d: pass
            times.append((time.perf_counter() - t) * 1000)
        except TimeoutError: pass
        time.sleep(max(0, 1 / hz - (time.perf_counter() - t)))
    times.sort()
    print(f'{len(times)}/{n} zurück, Median {times[len(times)//2]:.2f} ms, p95 {times[len(times)*95//100]:.2f} ms')
    assert len(times) >= n * .99
a = sys.argv
{'server': server, 'tcp': lambda: tcp(a[2], int(a[3]), int(a[4])), 'udp': lambda: udp(a[2], int(a[3]), int(a[4]), 60)}[a[1]]()
P
play() { ip netns exec gast python3 -I spiel.py "$@" 2>&1; }
ip netns exec host python3 -I spiel.py server >server.log 2>&1 &
join host host; host=$pid

# A device with the right ticket but an unknown key.
join gast fremd; fremd=$pid
play udp 10.77.0.1 7777 1 >/dev/null && bad "Fremder Schlüssel kam durch"
ok "fremder Schlüssel wird abgewiesen"
kill $fremd; wait $fremd || true

join gast gast; gast=$pid
ip -n gast route get 10.77.0.1 | grep -q wyrm0 || bad "keine Route"
[[ $(ip -n gast route | grep -c wyrm0) == 1 ]] || bad "mehr als eine Route"
r=$(play udp 10.77.0.1 7777 300) || bad "UDP: $r"
ok "UDP-Spiel: $r"
r=$(play tcp 10.77.0.1 25565 3000000) || bad "TCP: $r"
ok "TCP: $r Byte"
play tcp 10.77.0.1 22 9 >/dev/null && bad "Port 22 offen"
ok "anderer Port bleibt zu"
ip -n gast route add 192.168.50.5/32 dev wyrm0
play tcp 192.168.50.5 9100 9 >/dev/null && bad "Heimnetz offen"
ip -n gast route del 192.168.50.5/32 dev wyrm0
ok "Heimnetz bleibt zu"
sleep 1.2; grep -q '(Here, Port)' gast.log || bad "Ablehnung nicht gezählt"

# What the relay sees.
sleep .3; kill $dump; wait $dump || true
[[ $(stat -c %s relay.pcap) -gt 3000000 ]] || bad "Mitschnitt leer"
grep -qa 'GEHEIMER' relay.pcap && bad "Relay sieht Klartext"
ok "Mitschnitt am Relay ($(($(stat -c %s relay.pcap) / 1000)) kB) ohne Klartext"

# Left normally, and killed without any chance to tidy up.
kill $gast; wait $gast || true
state gast | diff - gast.vorher || bad "Gast hinterlässt Spuren"
ok "Gast geht: Routen wie vorher"
kill -9 $host; wait $host 2>/dev/null || true; sleep .3
state host | diff - host.vorher || bad "Host hinterlässt Spuren"
ok "Host abgestürzt: Routen wie vorher"
# Stopped halfway: the adapter exists, but the second route cannot be made.
sed 's/"peers":\[/"peers":[{"seat":2,"key":"'"$fp"'","address":"10.77.0.2"},/' host.json >halb.json
ip netns exec host "$bin/wyrmlink-node" start $d/halb.json >halb.log 2>&1 && bad "doppelte Adresse angenommen"
grep -q 'Route nicht angelegt' halb.log || bad "scheitert an anderer Stelle"
state host | diff - host.vorher || bad "halbe Einrichtung bleibt"
ok "halbe Einrichtung: nichts bleibt zurück"
# Another VPN already uses these addresses.
ip -n gast link add vpn type dummy; ip -n gast addr add 10.77.0.77/24 dev vpn; ip -n gast link set vpn up
state gast >gast.vpn
ip netns exec gast "$bin/wyrmlink-node" start $d/gast.json >konflikt.log 2>&1 && bad "Konflikt nicht bemerkt"
grep -q 'gehört auf diesem Rechner schon' konflikt.log || bad "Konflikt nicht erklärt"
state gast | diff - gast.vpn || bad "Konflikt hinterlässt Spuren"
ok "Adresskonflikt wird erklärt, nichts bleibt zurück"
sha256sum -c --quiet dns.vorher || bad DNS
ok "DNS unverändert"
kill $relay; wait $relay || bad "Relay endet nicht sauber"

# The same with a real server, an invitation and the program with the rights.
ip -n gast link del vpn
ip -n relay addr add 192.0.2.100/32 dev lo
ip -n host route add 192.0.2.100/32 via 192.0.2.5
ip -n gast route add 192.0.2.100/32 via 192.0.2.9
state host >host.vorher; state gast >gast.vorher
# Unencrypted is allowed on one's own computer only, so a cable leads there.
cat >kabel.py <<'P'
import socket, threading
s = socket.create_server(('127.0.0.1', 8080))
def go(a, b):
    try:
        while d := a.recv(65536): b.sendall(d)
    except OSError: pass
    for x in (a, b):
        try: x.shutdown(2)
        except OSError: pass
while True:
    a, _ = s.accept(); b = socket.create_connection(('192.0.2.100', 8080))
    for x, y in ((a, b), (b, a)): threading.Thread(target=go, args=(x, y), daemon=True).start()
P
word=ein-langes-kennwort
WYRMLINK_KENNWORT=$word WYRMLINK_RELAY_NAME=192.0.2.100 ip netns exec relay "$bin/wyrmlink-server" >vermittler.log 2>&1 &
middle=$!
for n in host gast; do ip netns exec $n python3 -I kabel.py >kabel-$n.log 2>&1 & done
sleep .7
echo $word | ip netns exec host "$bin/wyrmlink-node" gastgeber http://127.0.0.1:8080 >einladung.txt 2>&1 &
host=$!
for _ in {1..50}; do grep -q ^link einladung.txt && break; sleep .1; done
grep -q '^bereit' einladung.txt || { cat einladung.txt; bad "Runde nicht erstellt"; }
there=$(sed -n 's/^bereit Some(\(.*\))/\1/p' einladung.txt)
sleep .2
sed -n 's/^link //p' einladung.txt | ip netns exec gast "$bin/wyrmlink-node" gast >beitritt.log 2>&1 &
gast=$!
for _ in {1..50}; do grep -q ^bereit beitritt.log && break; sleep .1; done
grep -q "^bereit Some($there)" beitritt.log || { cat beitritt.log; bad "Beitritt gescheitert"; }
r=$(play udp "$there" 7777 120) || bad "UDP mit Einladung: $r"
ok "Einladung, UDP-Spiel: $r"
r=$(play tcp "$there" 25565 3000000) || bad "TCP mit Einladung: $r"
ok "Einladung, TCP: $r Byte"
play tcp "$there" 22 9 >/dev/null && bad "Port 22 offen"
ok "Einladung, anderer Port bleibt zu"
# Killed: the helper notices the closed pipe and takes the adapter along.
kill -9 $gast
wait $gast 2>/dev/null || true; sleep .5
state gast | diff - gast.vorher || bad "Gast hinterlässt Spuren"
ok "Gast abgestürzt: Hilfsprogramm räumt auf"
kill $middle; wait $middle || bad "Server endet nicht sauber"
for _ in {1..400}; do grep -q ^ende einladung.txt && break; sleep .1; done
grep -q '^ende' einladung.txt || bad "Host spielt ohne Server weiter"
wait $host || true; sleep .3
state host | diff - host.vorher || bad "Host hinterlässt Spuren"
ok "ohne Server endet die Runde von selbst, nichts bleibt zurück"
[[ -z $(pgrep wyrmlink-dienst) ]] || bad "Hilfsprogramm läuft weiter"
grep -q "$word" vermittler.log beitritt.log && bad "Kennwort im Protokoll"
[[ $(grep -c "$t0\|$hk\|$gk" ./*.log | awk -F: '{s+=$2} END {print s}') == 0 ]] || bad "Geheimnis im Protokoll"
ok "keine Geheimnisse in den Protokollen"
echo "Alles bestanden"
