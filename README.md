# ManaBus? (`manabus-tracker`)

Tracker bus realtime menggunakan API milik MitraDarat, TransJakarta, dan lain-lainnya (Untuk dukungan di kota lain akan ditambah kedepannya).

```
manabus-tracker/
├─ apps/
│  ├─ web/           Frontend Vue 3 + Vite + TS (Leaflet & MapLibre)
│  └─ proxy/         Backend Rust (axum + socketioxide + rust_socketio)
├─ ops/              docker-compose, Dockerfile, config Nginx
├─ docs/             Dokumentasi Public REST API
└─ scripts/          Help script
```
