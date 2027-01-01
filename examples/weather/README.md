# Contoh Widget Cuaca (`shellie` v0.7.0)

Sidebar cuaca vertikal berbasis **Open-Meteo** (gratis, tanpa API key) dengan fallback cache offline, prakiraan 6 hari, prakiraan 6 jam (tab `Cuaca` / `AQI` / `Angin`), dan grafik `<linechart>`.

## Cara Pasang

1. Salin script, widget, dan stylesheet ke `~/.config/shellie/`:
   ```bash
   mkdir -p ~/.config/shellie/scripts ~/.config/shellie/widgets
   cp examples/weather/scripts/weather.py ~/.config/shellie/scripts/
   chmod +x ~/.config/shellie/scripts/weather.py
   cp examples/weather/widgets/weather.xml ~/.config/shellie/widgets/
   cp examples/weather/weather.css ~/.config/shellie/
   ```
2. Tambahkan `@import url("weather.css");` pada bagian bawah `~/.config/shellie/style.css`.
3. (Opsional) Atur lokasi lewat env sebelum menjalankan `shellie` (default: Bandung):
   ```bash
   SHELLIE_WEATHER_LAT=-6.2088
   SHELLIE_WEATHER_LON=106.8456
   SHELLIE_WEATHER_CITY=Jakarta
   ```
4. Validasi & buka panel:
   ```bash
   shellie validate ~/.config/shellie
   shellie reload
   shellie toggle weather
   ```

Untuk mengganti lokasi langsung dari `weather.xml`, tambahkan argumen CLI pada `exec`:
`exec="python3 ~/.config/shellie/scripts/weather.py --lat -6.2088 --lon 106.8456 --city Jakarta"`

Cache fallback offline otomatis tersimpan di `~/.cache/shellie/weather-last.json` (menambahkan flag `"stale": true` jika koneksi gagal).
