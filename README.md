# lpm

Jeden menedżer pakietów z interfejsem w terminalu: system (`rpm-ostree --apply-live`), Flatpak,
distrobox (deb, rpm, pacman, AUR) i programy dla Windows przez Lutrisa.

**Instaluje, usuwa i aktualizuje programy**, po potwierdzeniu. System: `sudo rpm-ostree install
--apply-live` (tylko Fedora Atomic i CrystalOS; na starszym CrystalOS, którego aktualizator znał
tylko `bootc upgrade`, system przestaje się po tym sam aktualizować). Flatpaki (`--user`, a gdy repozytorium jest tylko
systemowe, `--system`).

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
lpm history            # co i kiedy; lpm undo cofa ostatnią zmianę
lpm hold vlc           # nie aktualizuj (Flatpak, pacman); lpm unhold vlc
lpm export lista.json  # na drugim komputerze: lpm import lista.json
lpm clean              # nieużywane runtime'y i pamięć podręczna
lpm rollback           # poprzednia wersja systemu (rpm-ostree)
lpm info vlc --json
lpm completions fish >~/.config/fish/completions/lpm.fish
```

Przed instalacją lpm sprawdza wolne miejsce, pokazuje uprawnienia Flatpaka, a dla AUR PKGBUILD
(przy kolejnej instalacji same różnice). Historia obejmuje zmiany od wprowadzenia dziennika.

## Interfejs

Pisanie szuka (w widokach „Zainstalowane” i „Aktualizacje” filtruje). Po zejściu strzałką na listę
działają też skróty literowe. Przed każdą zmianą jest potwierdzenie ze źródłem, wersją i rozmiarem;
`p` pokazuje dokładne polecenia.

| Klawisz | Co robi |
| --- | --- |
| `↑↓`, `PgUp`, `PgDn`, mysz | wybór programu |
| `←→` | źródło |
| `Enter` | instaluj, uruchom albo aktualizuj |
| `Del` | usuń |
| `Spacja` | zaznacz kilka naraz (na liście) |
| `u` / `Ctrl+U` | aktualizuj wybrany flatpak / wszystko |
| `x`, `Ctrl+X` | przerwij bieżące zadanie |
| `Tab` | szukaj, zainstalowane, aktualizacje |
| `?` | pomoc |
| `Esc` | cofnij o krok, na końcu wyjście |

Flatpaki instalują się w tle, jeden po drugim, a w tym czasie można szukać dalej. To, co potrzebuje
hasła (system, kontenery, AUR), przejmuje na chwilę terminal.
