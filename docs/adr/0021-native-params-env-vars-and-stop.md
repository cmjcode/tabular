# ADR 0021: Parameter native, variabel `{{KEY}}` sebelum Safety mode, dan Stop yang menyimpan baris

Tanggal: 2026-12-19 · Status: Diterima, diterapkan 2026-12-19

## Konteks

Tiga hal di jalur eksekusi editor SQL membuat hasil sulit dipercaya:

- Dialog parameter menyisipkan nilai sebagai literal ber-escape ke dalam teks SQL. Escaping
  per dialek benar, tetapi nilai tetap menjadi bagian dari SQL dan dari riwayat query.
- `{{KEY}}` dari environment project diganti di `prepare_query_job`, setelah
  `connection_safety::assess` menilai teks yang masih berisi `{{t}}`, dan tidak diganti sama
  sekali di tab manual-commit (sesi).
- Hasil besar baru tampil setelah selesai dibaca, dan Cancel membuang baris yang sudah ada.

## Keputusan

1. **Parameter diikat native** (`query_params::bind`): `$n` di PostgreSQL (nama yang sama
   memakai nomor yang sama), `?` di MySQL/SQLite, `@Pn` di SQL Server. Satu `BoundStatement`
   per statement (pemecah `split_sql_segments` yang sama dengan teks riwayat), satu job per
   statement lewat `QueryExecutionOptions.params`. Jenis "SQL expression" tetap disisipkan
   sebagai teks. Di PostgreSQL `?` adalah operator jsonb, bukan parameter.
2. **Tab manual-commit, skrip MsSQL dengan `GO`, dan engine non-SQL** tetap memakai literal
   ber-escape: sesi belum membawa parameter, dan batch `GO` tidak dipecah per `;`.
3. **Riwayat** menyimpan teks `:nama` ditambah `-- params: :a, :b`, tidak pernah nilai atau
   placeholder driver (`jobs.history_text`, kunci = SQL yang dijalankan).
4. **`{{KEY}}` diganti sebelum Safety mode** (`editor::resolve_env_vars`) di semua jalur editor:
   pool, sesi, dialog parameter, dan `run_query_for_active_tab`. Substitusi di
   `prepare_query_job` dihapus agar nilai berisi `{{` tidak diganti dua kali. Statement dipecah
   dari teks asli lalu diganti satu per satu. Variabel tak dikenal atau secret menolak query
   (bila koneksi punya project dengan environment); koneksi tanpa environment tidak diubah.
   Editor menandainya sebagai SQL2011.
5. **Stop** (`StopFlag`) menghentikan pembacaan stream, membatalkan statement di server, dan
   mengirim baris yang sudah terbaca sebagai hasil `stopped`. 500 baris pertama dikirim lebih
   awal sebagai pesan `partial` untuk tab aktif.

## Konsekuensi

- PostgreSQL mengirim teks sebagai `text`: membandingkan dengan kolom tanggal/boolean butuh
  cast (`:d::date`) atau jenis SQL expression, sama seperti `agent::bound_query`.
- MySQL yang menolak protokol prepared statement (1295) tidak bisa memakai parameter; pesan
  meminta jenis SQL expression.
- Stop pada statement tulis membatalkannya, sama dengan Cancel.
- Teks berisi `{{x}}` di string literal pada koneksi ber-environment ditolak bila `x` tidak
  ada di environment.
- Parameter di tab manual-commit belum diikat native (lanjutan: `SessionCommand::Execute`
  membawa parameter).
