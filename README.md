# lpm

Jeden menedżer pakietów z interfejsem w terminalu: system (`rpm-ostree --apply-live`), Flatpak,
distrobox (deb, rpm, pacman, AUR) i programy dla Windows przez Lutrisa.

**Instaluje i usuwa flatpaki i pakiety systemowe**, po potwierdzeniu. System: `sudo rpm-ostree install
--apply-live` (tylko Fedora Atomic i CrystalOS; CrystalOS przestaje się po tym sam aktualizować,
dopóki aktualizator używa `bootc upgrade`). Flatpaki (`--user`, a gdy repozytorium jest tylko
systemowe, `--system`). Dla kontenerów i AUR `Enter` pokazuje polecenie, ale niczego nie uruchamia.

- **flatpak:** `flatpak search`
- **rpm:** `dnf repoquery`; bez `dnf` lista pakietów Fedory 45 i RPM Fusion (ok. 22 MB,
  w `~/.cache/lpm`, odświeżana po tygodniu; potrzebne `curl`, `zstd`, `gzip`, `sha256sum`)
- **aur:** publiczne API `aur.archlinux.org` (przez `curl`)

Szybkość: z katalogów Flatpaka lpm robi w `~/.cache/lpm` własny, mały indeks. Odpowiedzi AUR,
Snapa i archlinux.org pamięta 10 minut. Stare listy pakietów służą dalej, a nowe pobiera w tle
osobny proces. Pobrane pliki list zostają w `~/.cache/lpm/lists` (ok. 45 MB), żeby nie ściągać
drugi raz tego, co się nie zmieniło.

```bash
cargo run --release              # prawdziwe wyszukiwanie
cargo run --release -- htop      # od razu z zapytaniem
cargo run --release -- --demo    # przykładowe dane, instalacje na niby
```

Bez interfejsu:

```bash
lpm search vlc         # wyniki z numerami, --all pokazuje wszystkie
lpm info vlc           # wersje, rozmiar i skąd zainstalować
lpm install 2          # numer z ostatniego wyszukiwania (ważny godzinę)
lpm list               # programy; --all także biblioteki i zależności
lpm install vlc        # albo -i; dodaj --nc (--no-confirm), żeby nie pytał
lpm remove vlc         # -r
lpm update             # -u  (flatpaki i system)
lpm refresh            # -ref
lpm --ver
```

Klawisze: `↑↓` program, `←→` źródło, `Enter` instaluj, `Del` usuń, `Ctrl+U` aktualizuj wszystko,
`Tab` widok, `Esc` wyjście.
