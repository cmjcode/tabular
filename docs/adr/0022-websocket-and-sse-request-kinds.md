# ADR 0022: WebSocket dan SSE sebagai jenis request, sesi di runtime bersama

Tanggal: 2026-12-19 · Status: Diterima, diterapkan di Wave 2G (`roadmap/wave-2g-websocket-sse`).

## Konteks

Roadmap §3.2 butir 7 meminta WebSocket dan Server-Sent Events sebagai jenis request di
REST client. Tab request selama ini mengirim satu request dan menunggu satu respons
(`http_send::send_blocking_with` di thread latar). Stream butuh koneksi yang hidup lama,
pesan dua arah (WebSocket), dan log yang terus bertambah tanpa membekukan UI.

`tokio-tungstenite` sudah ada di tree, tetapi hanya untuk fitur `collab`. gRPC butuh
HTTP/2, `tonic`, dan `prost-reflect` (semuanya baru dan berat) serta editor pesan dari
proto/reflection.

## Keputusan

1. **`RequestKind { Http, WebSocket, Sse }`** di `HttpClientState` dan `SavedRequest`.
   `Http` tidak ditulis ke file collection dan blob sync, jadi file lama tidak berubah.
2. **Sesi headless di `src/http_stream/`** pada runtime tokio bersama (`runtime::shared`).
   Event mengalir ke UI lewat `std::sync::mpsc` (dibaca `try_recv`, paling banyak 500 per
   frame); perintah dari UI lewat `tokio::sync::mpsc`. `StreamHandle::drop` menghentikan
   task, jadi menutup tab, mengganti jenis, atau membuka request lain menutup koneksi.
   `StreamUiState` punya `Clone` sendiri yang tidak membawa koneksi.
3. **SSE lewat reqwest** dengan `ClientSettings::builder_for_stream` (pengaturan Wave 2A
   tanpa batas waktu total; batas koneksi tetap) dan jar cookie collection. Parser
   event-stream mengikuti WHATWG.
4. **WebSocket lewat `tokio-tungstenite`**, kini tidak opsional (`collab = ["dep:yrs"]`),
   ditambah `native-tls` langsung untuk konektor "Verify TLS: off". Proxy dan sertifikat
   klien tidak berlaku untuk WebSocket; UI menyebutnya.
5. **Auth**: hanya auth yang bisa menjadi header statis (`http_auth::static_headers`).
   Digest, NTLM, AWS, OAuth 1.0, dan OAuth 2.0 tanpa token gagal sebelum koneksi.
6. **Production**: membuka koneksi ke environment Production meminta konfirmasi sekali per
   koneksi; pesan pada koneksi itu tidak bertanya lagi.
7. **Log hanya di memori**: 2.000 pesan per tab (yang tertua dibuang dan dihitung), teks
   per pesan dipotong 1 MB. Tidak masuk sesi, disk, sync, atau AI.
8. **gRPC jadi plan sendiri**, mulai dari model event `StreamHandle` ini.

## Akibat

- Build tanpa `collab` kini ikut mengompilasi `tokio-tungstenite` (sudah ada di
  `Cargo.lock`, tanpa dependensi sistem baru karena OpenSSL Linux sudah di-vendor).
- Sub-protokol (Socket.IO, STOMP, graphql-ws) dan kirim pesan biner belum didukung.
