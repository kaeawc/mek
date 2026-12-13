# mek-tunnel

TLS tunnels: wrap any TCP service in rustls (server side) or reach one through TLS (client side), with optional mTLS, HTTP/2 multiplexing, dynamic targets and SNI routing.

An internal crate of [mek](https://github.com/kaeawc/mek): its API follows what the
rest of the workspace needs and may change
in any release. It is not meant as a standalone library.
