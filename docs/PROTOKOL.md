# Protokół `lpm` dla okien (Amethyst, LStore, Quartz)

`lpm` jest jedynym silnikiem zarządzania programami na CrystalOS.
Okna nie wykonują samodzielnie `apt`, `dnf`, `pacman`, `distrobox`, `flatpak` ani `rpm-ostree` — tylko wywołują `lpm`.

## Ogólne zasady

- Wszystkie polecenia odczytujące dane zwracają pojedynczy obiekt JSON na `stdout` (`--json` albo `plan`).
- Polecenia wykonujące zmiany (`install`, `remove`, `aur`, `setup`, `update`, `migrate`):
  - **Bez `--json`** (np. obecny `LStore` z `--gui`): wypisują czytelne linie tekstowe na `stdout`/`stderr`. W trybie `--gui` każde `sudo` jest zamieniane na `pkexec`, a pytania interaktywne są wyłączone (`--no-confirm`).
  - **Z `--json`**: wypisują **NDJSON** (jedna linia = jeden obiekt JSON) ze zdarzeniami postępu.
    `install`, `aur`, `remove` i `update` wymagają wtedy `--gui` albo `--no-confirm`; bez tego kończą się błędem.
    Wyjście narzędzi pod spodem przychodzi jako zdarzenia `log`; `title` zdarzeń `step` to nazwa czynności, nie polecenie.
    Zdarzenie `done` po usunięciu programu Windows ma `kept: true` (lpm tylko otwiera Bottles, wpis zostaje).
- Bez `--debug` polecenia i wyjście narzędzi są ukryte; pełny dziennik: `~/.local/state/lpm/last.log`.
- Komunikaty błędów bez `--json` trafiają na `stderr` z prefiksem `lpm: `.
- Przekazywanie argumentów zawsze bez powłoki; zapytania i nazwy zaczynające się od `-` należy czyścić po stronie okna lub przekazywać jako pełną ścieżkę.

## Kody wyjścia

| Kod | Znaczenie |
| --- | --- |
| `0` | Sukces |
| `1` | Błąd (np. nieprawidłowy argument, nieudana instalacja, brak pliku) |
| `3` | Tylko dla `lpm update` na CrystalOS: **zepsuta wersja systemu została pominięta** przez `/usr/libexec/crystalos/system-action upgrade` |

## 1. Lista zainstalowanych (`list`)

### Polecenie

```bash
lpm list --json
```

### Przykład odpowiedzi

```json
{
  "packages": [
    {
      "name": "alpha",
      "source": "ubuntu",
      "id": "alpha",
      "kind": "deb",
      "registry_id": "deb-alpha",
      "legacy_id": "deb-alpha",
      "desktop": "amethyst-deb-alpha.desktop",
      "desktop_files": ["/usr/share/applications/alpha.desktop"],
      "commands": "",
      "container": "amethyst-deb"
    },
    {
      "name": "Tool",
      "source": "appimage",
      "id": "/home/user/Applications/Tool.AppImage",
      "kind": "appimage",
      "registry_id": "appimage-Tool",
      "legacy_id": "appimage-Tool",
      "desktop": "amethyst-appimage-Tool.desktop",
      "desktop_files": ["/home/user/.local/share/applications/amethyst-appimage-Tool.desktop"],
      "commands": "",
      "container": null
    }
  ]
}
```

Zachowuje pełną zgodność z `LStore` (pola `name`, `source`, `id`).

## 2. Wyszukiwanie (`search`)

### Polecenie

```bash
lpm search --json [--no-flatpak] <zapytanie>
```

### Przykład odpowiedzi

```json
{
  "packages": [
    {
      "name": "htop",
      "summary": "Interactive process viewer",
      "variants": [
        {
          "source": "system",
          "id": "htop",
          "version": "3.5.0",
          "size_mb": 1,
          "installed": false,
          "why_not": null
        },
        {
          "source": "pacman",
          "id": "htop",
          "version": "3.5.0",
          "size_mb": 1,
          "installed": true,
          "why_not": null
        }
      ]
    }
  ],
  "errors": []
}
```

## 3. Plan (`plan`)

### Pakiet z repozytorium (LStore)

```bash
lpm plan install htop --from ubuntu
lpm plan remove htop --from ubuntu
```

Odpowiedź:

```json
{
  "commands": [
    "distrobox enter lpm-deb -- pkexec apt-get update",
    "distrobox enter lpm-deb -- pkexec apt-get install htop"
  ],
  "warning": "Instaluje się w kontenerze; pierwszy raz pobiera cały obraz systemu."
}
```

### Plik (`.deb`, `.rpm`, `.pkg.tar.zst`, `.pkg.tar.xz`, `.AppImage`, `.exe`, `.msi`, `.flatpakref`)

Dla AppImage plan ma też `icon` (ścieżka do ikony wyjętej bez uruchamiania pliku) i `replaces`
(starsza wersja, która po instalacji trafi do kosza). Oba pola bywają `null`.

```bash
lpm plan install /home/user/Pobrane/app.deb
```

Odpowiedź:

```json
{
  "kind": "deb",
  "label": "Pakiet Debiana i Ubuntu",
  "description": "app 1.2.3\nPrzykładowy opis pakietu",
  "container": "amethyst-deb",
  "commands": [
    "sh -c ... sh amethyst-deb docker.io/library/debian:13",
    "distrobox enter --name amethyst-deb -- true",
    "distrobox enter --name amethyst-deb -- sh -c ... sh /home/user/.cache/lpm/staging/app.deb"
  ],
  "warning": "Instaluje się w kontenerze distrobox; pierwszy raz pobiera obraz systemu."
}
```

## 4. Instalacja z postępem (`install`, `aur`)

### Polecenia

```bash
# Pakiet z repozytorium (zgodność z LStore — tekst)
lpm install htop --from ubuntu --gui --as htop

# Pakiet z repozytorium (NDJSON)
lpm install htop --from ubuntu --gui --json --as htop

# Instalacja z pliku (NDJSON)
lpm install /home/user/Pobrane/app.deb --gui --json
lpm install /home/user/Pobrane/Tool.AppImage --gui --json
lpm install /home/user/Pobrane/setup.exe --gui --json
lpm install /home/user/Pobrane/app.flatpakref --gui --json

# Pakiet z AUR w kontenerze Archa
lpm aur visual-studio-code-bin --gui --json
```

### Zdarzenia NDJSON

```json
{"event":"step","title":"Tworzenie kontenera (pierwszy raz trwa kilka minut)","index":1,"total":3}
{"event":"log","line":"Creating container..."}
{"event":"step","title":"Uruchamianie kontenera","index":2,"total":3}
{"event":"step","title":"Instalowanie /home/user/Pobrane/app.deb","index":3,"total":3}
{"event":"log","line":"LPM_PKG=app"}
{"event":"done","ok":true,"id":"deb-app","name":"app","kind":"deb","source":"ubuntu","container":"amethyst-deb"}
```

W razie błędu:

```json
{"event":"error","message":"Nie ma takiego pliku: /nie/istnieje.deb"}
```

## 5. Usuwanie (`remove`)

### Polecenia

```bash
# Według ID z rejestru (również przeniesionego z Amethystem)
lpm remove deb-alpha --gui --json

# Według nazwy pakietu i źródła (LStore)
lpm remove htop --from ubuntu --gui
```

### Zdarzenia NDJSON

```json
{"event":"step","title":"Usuwanie alpha","index":1,"total":1}
{"event":"done","ok":true,"id":"deb-alpha","name":"alpha"}
```

## 6. Przygotowanie środowisk (`setup`)

Obsługiwane rodzaje: `deb`, `rpm`, `arch`, `aur`, `windows` (Bottles).

```bash
lpm setup deb --gui --json
lpm setup rpm --gui --json
lpm setup aur --gui --json
lpm setup windows --gui --json
```

### Zdarzenia NDJSON

```json
{"event":"step","title":"Dodawanie Flathub","index":1,"total":3}
{"event":"step","title":"Instalowanie Bottles","index":2,"total":3}
{"event":"step","title":"Tworzenie środowiska Windows","index":3,"total":3}
{"event":"done","ok":true,"kind":"windows"}
```

## 7. Aktualizacja (`update`)

Na CrystalOS (gdy istnieje `/usr/libexec/crystalos/system-action`) aktualizacja systemu idzie przez:

```bash
pkexec /usr/libexec/crystalos/system-action upgrade
```

nie przez `rpm-ostree upgrade`. Kod wyjścia `3` oznacza, że zepsuta wersja systemu została pominięta.

```bash
lpm update --gui --json
lpm update --containers --gui --json   # bez aktualizacji systemu (okno Amethyst)
```

### Przykład zdarzeń NDJSON (pominięta zepsuta wersja)

```json
{"event":"step","title":"flatpak update --assumeyes","index":1,"total":3}
{"event":"step","title":"pkexec /usr/libexec/crystalos/system-action upgrade","index":2,"total":3}
{"event":"warning","code":3,"status":"skipped_broken_version","message":"Zepsuta wersja systemu została pominięta."}
{"event":"step","title":"distrobox upgrade amethyst-deb","index":3,"total":3}
{"event":"done","ok":true,"code":3,"skipped_broken_version":true}
```

Kod wyjścia procesu: `3`.

## 8. Migracja z Amethystem (`migrate`)

Migracja uruchamia się automatycznie przy pierwszym odczycie wspólnego rejestru (`~/.local/state/lpm/apps.json`). Można ją też wywołać ręcznie:

```bash
lpm migrate --json
```

### Przykład odpowiedzi

```json
{"event":"done","ok":true,"migrated_amethyst":2,"migrated_tsv":1,"warnings":[]}
```

Zasady bezpieczeństwa migracji:
- Oryginalne pliki `~/.local/share/amethyst/apps.json` i `~/.local/state/lpm/installed.tsv` nie są usuwane ani modyfikowane.
- Uszkodzony plik rejestru zwraca błąd i nie jest nadpisywany.
- Wpisy przeniesione z Amethystem zachowują nazwę kontenera (`amethyst-deb`, `amethyst-rpm`, `amethyst-arch`), dzięki czemu istniejące skróty w menu działają dalej.
- Powtórne uruchomienie migracji jest idempotentne (nie tworzy duplikatów).

## 9. Odpowiedniki poleceń `amethyst --help`

| `amethyst` | `lpm` |
| --- | --- |
| `amethyst [PLIK]` | `lpm install PLIK` / `lpm list` / `lpm` |
| `amethyst install PLIK` | `lpm install PLIK` |
| `amethyst aur NAZWA` | `lpm aur NAZWA` (lub `lpm install NAZWA --from aur`) |
| `amethyst setup RODZAJ` | `lpm setup deb\|rpm\|arch\|aur\|windows` |
| `amethyst list` | `lpm list` / `lpm list --json` |
| `amethyst update` | `lpm update` |
| `amethyst remove ID` | `lpm remove ID` |
