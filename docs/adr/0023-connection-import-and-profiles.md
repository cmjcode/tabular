# ADR 0023: Impor DataGrip/TablePlus dan profil SSH/kredensial yang disalin saat koneksi dimuat

Tanggal: 2026-12-19 · Status: Diterima, diterapkan 2026-12-19

## Konteks

Impor koneksi hanya mendukung DBeaver. Pengguna dengan banyak koneksi di balik satu bastion
harus mengganti key atau password SSH di setiap koneksi satu per satu, begitu juga
username/password database yang dipakai bersama.

## Keputusan

1. **Satu alur impor** (`connection_mgr::ImportSource`, `plan_import`, `apply_import`) untuk
   DBeaver, DataGrip (`dataSources.xml` + `dataSources.local.xml` + `sshConfigs.xml`, dibaca
   dengan `roxmltree`) dan TablePlus (`Connections.plist`). File dibaca dan di-parse di job
   latar. Duplikat dicari dengan `deeplink::find_matching_connection`, juga di dalam file yang
   sama. **Password tidak pernah diimpor.**
2. **Plist biner** diubah ke XML dengan `/usr/bin/plutil` (macOS saja,
   `managed_policy::plist_to_xml`); tidak ada crate `plist`. Di platform lain impor ditolak
   dengan pesan untuk mengekspor XML. XML dipakai, bukan JSON, karena konversi JSON `plutil`
   menolak `<date>`/`<data>`.
3. **Profil disimpan di `connections.db`** (`ssh_profiles`, `credential_profiles`); koneksi
   hanya menyimpan `ssh_profile_id`/`credential_profile_id`. Skema dibuat oleh
   `connection_profiles::ensure_schema` dari kedua jalur inisialisasi dan dari setiap operasi
   profil.
4. **Nilai profil disalin ke `ConnectionConfig` saat dimuat** (`apply_linked` di setiap pemuat
   `connections.db`). Tunnel SSH, pool dan driver tidak berubah. Saat koneksi disimpan, password
   milik profil dikosongkan (`without_profile_secrets`), jadi rahasia profil hanya ada di bawah
   `ssh_profile:<id>:password` / `credential_profile:<id>:password` di `secrets.rs`.
5. **Rahasia profil yang tidak terbaca** dicatat per koneksi (`connection_profiles::load_error`)
   dan `ssh_tunnel` menolak sebelum menjalankan `ssh`: "SSH profile '<name>' password
   unavailable". Tunnel tidak pernah dicoba dengan password kosong.
6. **Menyimpan profil** memutus pool dan tunnel koneksi yang menautkannya, lalu memuat ulang
   koneksi. Menghapus profil yang masih dipakai ditolak dan menyebut koneksinya.
7. **Impor menautkan profil SSH**: bastion yang sama (host tanpa beda huruf besar/kecil, port,
   user) memakai profil yang ada, selain itu satu profil baru `<user>@<host>` per bastion.

## Konsekuensi

- Profil bersifat pribadi: tidak ikut sync tim, ekspor, MCP atau session.
- Proses lain (MCP, CLI) yang membaca database lama tetap jalan: id profil dibaca dengan query
  yang menoleransi kolom yang belum ada.
- Impor DBeaver kini juga memakai folder DBeaver sebagai sub-folder di
  "Imported from DBeaver".
