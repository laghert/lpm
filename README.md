# lpm

Jeden menedżer pakietów z interfejsem w terminalu: system (`rpm-ostree --apply-live`), Flatpak,
distrobox (deb, rpm, pacman, AUR) i programy dla Windows przez Lutrisa.

**Na razie tylko wyszukuje.** `Enter` pokazuje polecenie, ale niczego nie uruchamia.

- **flatpak:** `flatpak search`
- **rpm:** `dnf repoquery`; bez `dnf` lista pakietów Fedory 45 z dl.fedoraproject.org (ok. 21 MB,
  w `~/.cache/lpm`, odświeżana po tygodniu; potrzebne `curl`, `zstd`, `sha256sum`)
- **aur:** publiczne API `aur.archlinux.org` (przez `curl`)

```bash
cargo run --release              # prawdziwe wyszukiwanie
cargo run --release -- htop      # od razu z zapytaniem
cargo run --release -- --demo    # przykładowe dane, instalacje na niby
```

Klawisze: `↑↓` program, `←→` źródło, `Enter` instaluj, `Del` usuń, `Ctrl+U` aktualizuj wszystko,
`Tab` widok, `Esc` wyjście.
