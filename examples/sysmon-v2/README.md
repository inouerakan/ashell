# Contoh System Monitor v2 (`shellie` v0.7.0)

Upgrade panel `sysmon` dengan komponen reusable `SysStatTile`, pengunci lebar `fixed-width="360"`, tombol refresh manual `source.refresh('sysmon')`, dan grafik `<linechart fill="true">` 20 titik terakhir untuk CPU & RAM.

## Cara Pasang

1. Salin script, komponen, widget, dan stylesheet ke `~/.config/shellie/`:
   ```bash
   mkdir -p ~/.config/shellie/scripts ~/.config/shellie/components ~/.config/shellie/widgets
   cp examples/sysmon-v2/scripts/sysmon.sh ~/.config/shellie/scripts/
   chmod +x ~/.config/shellie/scripts/sysmon.sh
   cp examples/sysmon-v2/components/SysStatTile.xml ~/.config/shellie/components/
   cp examples/sysmon-v2/widgets/sysmon.xml ~/.config/shellie/widgets/
   cp examples/sysmon-v2/sysmon.css ~/.config/shellie/
   ```
2. Tambahkan `@import url("sysmon.css");` pada bagian bawah `~/.config/shellie/style.css`.
3. Validasi & buka panel:
   ```bash
   shellie validate ~/.config/shellie
   shellie reload
   shellie toggle sysmon
   ```

Histori 20 titik CPU% dan RAM% disimpan sebagai ring buffer di `${XDG_RUNTIME_DIR:-/tmp}/shellie-sysmon-hist.json` dan di-pause otomatis saat panel tertutup (`pause-when-hidden="true"`).
