# ADR 0060: Mock server dari contoh respons collection

Tanggal: 2026-12-19 · Status: Diterima, diterapkan 2026-12-19 (Wave 7C)

## Konteks

Frontend dan aplikasi mobile perlu memanggil API sebelum backend selesai. Tabular sudah
menyimpan request per collection (dibuat manual, di-generate dari repository, atau di-import
dari OpenAPI lewat importer Gelombang 2), tetapi belum menyimpan contoh respons dan belum bisa
menjawab permintaan HTTP.

## Keputusan

1. **Contoh respons ada di request collection**: `SavedRequest::examples` (status, header,
   body, default). Ditulis hanya bila tidak kosong supaya checksum sync request lama tetap.
   Ikut sync di blob body yang terenkripsi.
2. **Sumber contoh**: tombol "Save response as example" di respons request yang tersimpan,
   dan import/re-sync OpenAPI (`openapi_examples`: `example`, `examples`, atau sampel dari
   schema; 2xx pertama jadi default). Modul ini hanya memakai API publik importer
   (`parse_document`, `resolve_ref`, `sample_from_schema`) supaya konsolidasi pemuatan spec
   (Wave 6B) tidak bentrok. Re-sync hanya mengisi request yang belum punya contoh.
3. **Header rahasia tidak pernah disimpan**: `Set-Cookie`, `Cookie`, `Authorization`,
   `Proxy-Authorization`, dan nama yang lolos `repo_setup::env_files::is_secret_key` setelah
   `-` diganti `_`.
4. **Pencocokan route murni** (`mock_server::routes`): template route, atau path URL bila
   path URL berakhiran template dengan prefix tambahan (`/v1` dari server spec). Literal lebih
   banyak menang, lalu literal lebih awal, lalu urutan collection. HEAD memakai GET.
5. **Pemilihan contoh**: `X-Mock-Example` / `?__example=` (nama), lalu `X-Mock-Status`, lalu
   default, lalu yang pertama. Tanpa contoh: 501 dengan petunjuk. CORS aktif secara default
   (preflight dijawab 204).
6. **Keamanan listener**: hyper http1 di runtime bersama; bind 127.0.0.1 kecuali user memilih
   jaringan (peringatan, tidak pernah diingat); tidak pernah mulai otomatis (tab hasil restore
   berhenti); body permintaan dibatasi 10 MB (413), 256 koneksi, timeout header 30 detik.
   Handle disimpan di `Tabular::mock_servers`; drop handle menutup listener dan memutus
   koneksi (`JoinSet`), dipanggil saat tab ditutup dan saat aplikasi keluar.
7. **CLI** `tabular mock <collection|project>` memakai modul yang sama.

## Konsekuensi

- Klien lama yang belum mengenal `examples` akan menghapus contoh saat ia mengirim ulang
  request yang sama lewat sync (field tidak dikenal tidak ikut dikirim).
- Tidak ada templating body, state CRUD, proxy ke backend asli, atau HTTPS; dicatat sebagai
  pekerjaan lanjutan di rencana Wave 7C.
