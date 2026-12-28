# Network stack

`kernel/src/net/` contains the network protocols. The drivers (e1000/e1000e,
RTL8168, virtio-net) pass received Ethernet frames to the stack and send the
frames it builds. The stack speaks IPv4 and IPv6.

## Layers

| Layer | File | Notes |
|---|---|---|
| Ethernet | `mod.rs` | Framing, interface table, routing, receive dispatch |
| ARP | `arp.rs` | Cache plus a queue of packets waiting for a reply |
| IPv4 | `ip.rs`, `frag.rs` | Checksums, fragmentation on send, reassembly on receive (16 packets, 15 s timeout) |
| IPv6 | `ip6.rs`, `ip6wire.rs` | Neighbor discovery, duplicate address detection, SLAAC, ICMPv6, MLDv2 reports, fragmentation, path MTU |
| ICMP | `icmp.rs` | Echo, destination unreachable (sent with a rate limit, reported to sockets) |
| UDP | `udp.rs` | Datagram sockets |
| TCP | `tcp.rs` | Client and server, retransmission, congestion control |
| DHCP | `dhcp.rs`, `dhcpwire.rs` | One client task for all interfaces; renews leases, asks again when the cable is plugged back in |
| DNS | `dns.rs`, `dnswire.rs` | Cached resolver; follows CNAME chains asks for A and AAAA records together |
| Sockets | `socket.rs` | Socket system calls and `poll` integration |

`checksum.rs` holds the shared checksum code.

## TCP

Out-of-order segments are queued and reported with selective acknowledgements
(SACK, RFC 2018). The sender keeps the reported ranges (`tcpsack.rs`) and resends
only what is missing, paced by proportional rate reduction (RFC 6675, 6937).
Peers without SACK get NewReno recovery. On connections with window scaling the
window grows along the CUBIC curve (`cubic.rs`, RFC 9438). The retransmission timer
follows RFC 6298. ACKs are delayed up to 40 ms (every second full segment), and
Nagle's algorithm is used. The TCP options are MSS, window scaling (RFC
7323) and SACK. Send and receive limits start at 64 KiB and grow up to
2 MiB when both sides support scaling and the connection needs it. The buffers
of all connections share a budget of one eighth of RAM. Option and window
arithmetic is in `tcpwire.rs`, the buffers are in `tcpbuf.rs`.

The stack supports loopback (`127.0.0.1`, `::1`) without a network card.

## IPv6

TCP, UDP and the socket layer use one address type, `Addr` (16 bytes; IPv4 is
stored as `::ffff:a.b.c.d`), so the same code serves both versions and a
listening socket accepts both.

Each interface gets a link-local address derived from its MAC address. When a
router advertises a /64 prefix, a random address is created in it, so the MAC
address is not visible outside. New addresses are checked for duplicates before
use. DNS servers from router advertisements are used when DHCP gave none.

Names resolve to IPv6 addresses only when there is a global address and a
router. Programs try the addresses in order and give up on a silent one after
two seconds when another is left. Not implemented: DHCPv6, manual IPv6 settings,
and redirects.

## Sockets and configuration

System calls: `SOCKET`, `BIND`, `CONNECT`, `LISTEN`, `ACCEPT`, `SENDTO`,
`RECVFROM`, `SHUTDOWN`, plus `NETINFO` (interface settings), `RESOLVE` (name to
addresses) and `NETCONF` (manual address or back to DHCP, root only). Manual settings
are kept in `/etc/ag` and applied by `init` at boot. `/proc/net` lists
interfaces, TCP connections and UDP ports.

Local stream sockets (`kernel/src/local.rs`, similar to Unix sockets, able to
pass file descriptors) are separate from the network stack; the desktop uses
them to talk to its applications.

## TLS and HTTP

TLS is in userspace, in `userspace/liblarp/src/tls/`: a TLS 1.3 client, and a
TLS 1.2 client limited to ECDHE with AEAD cipher suites. Certificate chains are
checked against the Mozilla roots in `/etc/ssl/certs.pem`. `fetch` and the
browsers `gez` and `tarayici` use it; the HTTP code is in
`liblarp/src/http.rs`, and the browsers share `liblarp/src/webnet.rs`.

The random bytes used for TLS come from `/dev/random`, a ChaCha20 generator with
fast key erasure (`kernel/src/rng/`). It is seeded from RDSEED/RDRAND, timing
jitter and interrupt times, reseeds regularly, and blocks readers until enough
entropy has been collected. An installed system also carries a secret seed from
one boot to the next in `/etc/rastgele-tohum`.

## Time synchronization

`ntp` is an SNTP client. It sends several queries over UDP, picks the reply with
the smallest delay, computes the clock offset and sets the system time with the
root-only `SETTIME` system call. It writes the hardware clock only with `-w` or
if `/etc/ntp.conf` asks for it. `init` starts `ntp -a` in the background at
boot.

## Missing

SSH and Wi-Fi are not implemented (see stage 20 in `PLAN.md`).
