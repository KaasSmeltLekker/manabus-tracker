# ManaBus? (`manabus-tracker`)

Tracker bus realtime berbasis web (TransJakarta aktif; dukungan untuk kota lain menyusul).

```
manabus-tracker/
├─ apps/
│  ├─ web/           Frontend Vue 3 + Vite + TS (Leaflet & MapLibre)
│  └─ proxy/         Backend Rust (axum + socketioxide)
├─ ops/              docker-compose, Dockerfile, config Nginx
├─ docs/             Dokumentasi Public REST API
└─ scripts/          Help script
```
