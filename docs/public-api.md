# ManaBus? Public API (`v1`)

API JSON *read-only* dari `manabus-proxy`. No need for an API key, CORS is already open (`*`), lengkap dengan header `X-Content-Type-Options: nosniff`. Data yang dikasih pure real-time telemetry di lapangan (fake/dummy units will not pop up too).

- **Base URL**: `https://manabus-proxy-latest.onrender.com/api/v1` (atau pakai `https://<domain-kamu>/api/v1`, kalau jalanin lokal: `http://localhost:8080/api/v1`)
- **Rate limit**: Maksimal `120` req/menit per IP. Kalau kebablasan, bakal kena `429` plus header `Retry-After`. Header `X-RateLimit-Limit` dan `X-RateLimit-Remaining` selalu ikut di tiap respons biar gampang pantau kuota.

## Daftar Endpoint

| Method & Path | Query | Gunanya buat apa? |
| --- | --- | --- |
| `GET /api/v1` | — | Info dasar API, rate limit, daftar kota & endpoint (`max-age=300`) |
| `GET /api/v1/status` | — | Cek status koneksi (`upstream_connected`, `temanbus_connected`, `jakarta_connected`) & jumlah bus yang lagi aktif per kota (`no-store`) |
| `GET /api/v1/cities` | — | List semua kota (`id`, `pref`, `name`, `operator`, `short_code`, `source`, `center`, `live_buses`) (`no-store`) |
| `GET /api/v1/cities/:city/corridors` | `q` | Daftar jalur/koridor & info rutenya (`max-age=60`) |
| `GET /api/v1/cities/:city/corridors/:code/stops` | `direction=a\|b` | Daftar halte/pemberhentian per koridor lengkap dengan urutan `sequence`-nya (`max-age=60`) |
| `GET /api/v1/cities/:city/stops` | `corridor`, `q` | Cari daftar halte/pemberhentian di suatu kota (`max-age=60`) |
| `GET /api/v1/cities/:city/buses` | `corridor`, `include_stale=true\|false` | Pantau posisi & telemetri bus secara *realtime* (`no-store`) |

### Catatan Format Data

- **`corridors` (Jakarta)**: Ada tambahan info `category` (`brt`, `lintas`, `royaltrans`, `jabodetabek`, `bandara`, `mikro`, `wisata`, `non_brt`), `color`, dan `active_buses`.
- **`stops` (Jakarta)**: Field `id`-nya pakai *slug* nama halte/bus stop huruf kecil (contoh: `petojo`, `monumen-nasional`) dan `is_hub` (`true` buat halte BRT, `false` buat bus stop non-BRT), jadi bukan pakai kode internal *upstream* yang bikin pusing.
- **`buses`**: Format datanya sudah diseragamkan (`id`, `name`, `plate`, `corridor`, `lat`, `lng`, `heading`, `speed_kmh`, `passengers`, `toward`, `next_stop_id`, `prev_stop_id`, `fix_age_s`, `stopped_s`, `stale`, `parked`).

## Kode `:city` (26 Wilayah)

Bebas mau pakai *slug* nama kota, singkatan, atau kode `pref`-nya:

| Wilayah | Operator | Nilai `:city` |
| --- | --- | --- |
| DKI Jakarta | Transjakarta | `jakarta`, `dki`, `dki-jakarta`, `jkt`, `tj`, `b`, `3101` |
| Kota Surabaya | Suroboyo Bus | `surabaya`, `sby`, `sb`, `3501` |
| Yogyakarta | Trans Jogja Istimewa | `yogyakarta`, `jogja`, `yk`, `1` |
| Kota Semarang | Trans Semarang | `semarang`, `sm`, `smg`, `0` |
| Jawa Tengah | Trans Jateng | `jateng`, `jawa-tengah`, `jt`, `jtg`, `3` |
| Kota Batam | Trans Batam | `batam`, `btm`, `bp`, `4` |
| Jawa Timur | Trans Jatim | `jatim`, `jawa-timur`, `jtm`, `5` |
| Kota Tangerang | Trans Tangerang Tayo | `tangerang`, `tng`, `tgr`, `tayo`, `6` |
| Kota Pekanbaru | Trans Metro Pekanbaru | `pekanbaru`, `pku`, `bm`, `70` |
| Kota Banjarmasin | Trans Banjarmasin | `banjarmasin`, `bjm`, `7` |
| Aceh | Trans Koetaradja | `aceh`, `koetaradja`, `banda-aceh`, `bl`, `9` |
| Kota Banjarbaru | Trans Banjarbaru | `banjarbaru`, `bjb`, `10` |
| Kab. Donggala | Trans Donggala | `donggala`, `dgl`, `dn/b`, `11` |
| Kota Palu | Trans Palu | `palu`, `plw`, `dn/a`, `12` |
| Kota Palembang | Trans Musi & Feeder LRT | `palembang`, `plg`, `bg`, `13` |
| Kota Medan | Trans Medan WB | `medan`, `mdn`, `3502` |
| Bali | Trans Metro Dewata | `bali`, `dewata`, `denpasar`, `15` |
| Kab. Banyumas (Teman Bus) | Trans Banyumas | `banyumas`, `purwokerto`, `bms`, `59` |
| Kota Surakarta (Teman Bus) | Batik Solo Trans | `solo`, `surakarta`, `bst`, `slo`, `soc`, `60` |
| Banjarbakula (Teman Bus) | Trans Banjarbakula | `banjarbakula`, `trans-banjarbakula`, `bkl`, `da`, `kalsel`, `61` |
| Kota Bandung (Teman Bus) | Metro Jabar Trans | `bandung`, `mjt`, `bdo`, `63` |
| Kota Palembang (Teman Bus) | Trans Musi | `trans-musi`, `musi`, `palembang-bts`, `msi`, `64` |
| Kota Balikpapan (Teman Bus) | Balikpapan City Trans | `balikpapan`, `bct`, `bpn`, `71` |
| Kota Manado (Teman Bus) | Trans Manado | `manado`, `mdc`, `db`, `100` |
| Kota Makassar | Trans Sulsel | `makassar`, `mks`, `sulsel`, `mamminasata`, `dd`, `23` |
| Kota Bogor | BisKita Trans Pakuan | `bogor`, `biskita`, `pakuan`, `bgr`, `boo`, `boo/f`, `68` |

## Contoh Penggunaan

```bash
curl "http://localhost:8080/api/v1/cities/jakarta/buses?corridor=1&include_stale=false"
curl "http://localhost:8080/api/v1/cities/jakarta/corridors/1/stops"
curl "http://localhost:8080/api/v1/cities/jakarta/stops?q=petojo"
curl "http://localhost:8080/api/v1/cities/surabaya/buses?corridor=R1"
curl "http://localhost:8080/api/v1/cities/bogor/corridors"
