# ManaBus? (`manabus-tracker`)

Tracker bus kota realtime untuk **Surabaya dan Yogyakarta** menggunakan API MitraDarat "BRT Nusantara" dan "Teman Bus" (Untuk dukungan di kota lain akan ditambah kedepannya).

```
manabus-tracker/
├─ apps/
│  ├─ web/           Frontend Vue 3 + Vite + TS (Leaflet & MapLibre)
│  └─ proxy/         Backend Rust (axum + socketioxide + rust_socketio)
├─ ops/              docker-compose, Dockerfile, config Nginx
├─ docs/             Dokumentasi Public REST API
└─ scripts/          Skrip bantu
```
