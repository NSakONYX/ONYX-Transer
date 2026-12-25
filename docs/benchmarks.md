# Benchmarki ONYX Transfer przed v1.0.0

Benchmark uruchamia backend aplikacji i natywny silnik z bieżącej rewizji, z osobnym profilem na każdym komputerze. Parowanie jest dwustronne, dane płyną przez TLS, a odbiorca zatwierdza każde żądanie przez API aplikacji. Pomiar CPU i RAM obejmuje backend i jego procesy potomne, zgodnie z trybem bez interfejsu graficznego.

## Stanowisko

1. Na obu fizycznych komputerach użyj tej samej rewizji repozytorium i wersji release silnika. Zapisz identyfikator z `git rev-parse HEAD`, wersje systemów, procesor, RAM, nośniki źródłowy i docelowy oraz systemy plików. Użyj lokalnych katalogów danych poza synchronizacją chmurową. Sprawdź wolne miejsce na obu woluminach i obsługę plików powyżej 4 GiB przez system plików.
2. Na czas próby zatrzymaj inne odbiorniki ONYX na testowym komputerze. Zezwól silnikowi na ruch TCP 7878 w prywatnej sieci testowej. Odbiornik używa też UDP 7879 do wykrywania, choć skrypty operują na podanym adresie IPv4. Na potrzeby wznowienia po fizycznej przerwie zapewnij ten sam adres IPv4 przed i po ponownym podłączeniu.
3. W próbie Ethernet użyj interfejsu przewodowego, w próbie Wi‑Fi bezprzewodowego. Podaj adres właściwego interfejsu odbiorcy. Wyłącz alternatywne ścieżki między hostami dla danej próby, w szczególności gdy planujesz odłączać kabel lub Wi‑Fi. Zapisz prędkość łącza, a dla Wi‑Fi także pasmo, kanał i warunki sygnału.
4. Zbuduj silnik i zainstaluj zależności w Pythonie 3.11 lub nowszym. Polecenia wykonuj z katalogu głównego repozytorium na obu komputerach.

**Windows PowerShell**

```powershell
python -m venv .venv
.\.venv\Scripts\Activate.ps1
python -m pip install -r backend/requirements.txt -r benchmarks/requirements.txt
cargo build --locked --release --manifest-path engine/Cargo.toml
New-Item -ItemType Directory -Force ../onyx-bench
```

Jeśli PowerShell blokuje aktywację, w tych poleceniach i dalszych przykładach zamiast `python` użyj `.\.venv\Scripts\python.exe`.

**Linux**

```sh
python3 -m venv .venv
. .venv/bin/activate
python -m pip install -r backend/requirements.txt -r benchmarks/requirements.txt
cargo build --locked --release --manifest-path engine/Cargo.toml
mkdir -p ../onyx-bench
```

Jeżeli gotowy silnik znajduje się w innym miejscu, dodaj globalne `--engine ŚCIEŻKA` przed nazwą polecenia benchmarku. W przykładach `../onyx-bench` oznacza katalog roboczy obok repozytorium. Możesz podać ścieżkę bezwzględną do innego lokalnego woluminu.

## Parowanie

Na nadawcy wyeksportuj tożsamość z profilu testowego `tx`, a na odbiorcy analogicznie z profilu `rx`.

```sh
python -m benchmarks --profile ../onyx-bench/tx identity ../onyx-bench/sender.onyxidentity
python -m benchmarks --profile ../onyx-bench/rx identity ../onyx-bench/receiver.onyxidentity
```

Wymień oba publiczne pliki `.onyxidentity`. Porównaj pełny odcisk z tym wyświetlonym w terminalu drugiego komputera, bezpośrednio lub przez zaufany kanał. Wykonaj odpowiednie polecenie na każdym hoście. W przykładach `SENDER_FP` i `RECEIVER_FP` oznaczają te zweryfikowane odciski, a `192.168.1.20` to przykładowy adres odbiorcy na wybranym łączu.

```sh
python -m benchmarks --profile ../onyx-bench/tx pair ../onyx-bench/receiver.onyxidentity --expect RECEIVER_FP
python -m benchmarks --profile ../onyx-bench/rx pair ../onyx-bench/sender.onyxidentity --expect SENDER_FP
```

Przy odwróceniu kierunku możesz wykorzystać dotychczasowe profile obu hostów. W poleceniach dostosuj wtedy profile i odciski do aktualnych ról.

## Dane wejściowe

Podaj istniejący plik, listę plików lub katalog przeszukiwany bez rekursji. W jednej próbie można użyć do 256 nazw unikatowych bez względu na wielkość liter. Dla dużego zestawu na Windows używaj krótkich ścieżek, ponieważ pojedyncza sesja przekazuje je silnikowi w wierszu poleceń.

```sh
python -m benchmarks prepare ../onyx-bench/100m.json "/ścieżka/do/istniejącego-pliku.bin"
python -m benchmarks prepare ../onyx-bench/small.json "../onyx-bench/istniejący-zestaw"
```

Alternatywnie wygeneruj dane na żądanie w nowym katalogu. Zapis pseudolosowych danych z systemowego generatora odbywa się w blokach do 4 MiB. Generator przed zapisem sprawdza miejsce na woluminie i wymaga zapasu 64 MiB. Każde polecenie uruchamiaj osobno dla wybranego rozmiaru. Łącznie 10 GiB i więcej wymaga dodatkowego `--allow-large`.

```sh
python -m benchmarks generate ../onyx-bench/data-100m --size 100MiB
python -m benchmarks generate ../onyx-bench/data-1g --size 1GiB
python -m benchmarks generate ../onyx-bench/data-10g --size 10GiB --allow-large
python -m benchmarks generate ../onyx-bench/data-50g --size 50GiB --allow-large
python -m benchmarks generate ../onyx-bench/data-small --mib 1 --count 100
python -m benchmarks generate ../onyx-bench/data-parallel --size 100MiB --count 4
python -m benchmarks prepare ../onyx-bench/100m.json ../onyx-bench/data-100m
```

Dla pozostałych zestawów użyj analogicznie `prepare`, np. `python -m benchmarks prepare ../onyx-bench/parallel.json ../onyx-bench/data-parallel`. Przekaż odbiorcy tylko manifest danego zestawu przed testem. Zawiera nazwy, rozmiary, SHA-256 i czasy haszowania. Pozostaw pliki źródłowe w tej samej lokalizacji i bez zmian przez całą próbę, w tym przez wznowienie. Zaplanuj odstęp po przygotowaniu manifestu i opisz stan cache dysku, ponieważ haszowanie czyta całe źródło.

## Transfer, wiele plików i sesje równoległe

Na odbiorcy uruchom polecenie z pustym lub nowym katalogiem docelowym i nową ścieżką raportu. Zaczekaj na komunikat `Receiver ready on TCP 7878.`. Następnie uruchom nadawcę z tym samym manifestem.

```sh
python -m benchmarks --profile ../onyx-bench/rx receive ../onyx-bench/100m.json ../onyx-bench/received-r01 --peer SENDER_FP --report ../onyx-bench/r01-rx.json
python -m benchmarks --profile ../onyx-bench/tx send ../onyx-bench/100m.json ../onyx-bench/data-100m --peer RECEIVER_FP --address 192.168.1.20:7878 --report ../onyx-bench/r01-tx.json
```

Odbiorca może potwierdzić każdy plik wpisując `y`. W pomiarach porównawczych dodaj po stronie odbiorcy `--approve`, aby operator z góry zatwierdził żądania sparowanego nadawcy dla nazw i rozmiarów z manifestu. Skrypt wysyła osobną decyzję akceptacji dla każdego takiego żądania. Stosuj tę samą metodę zatwierdzania we wszystkich porównywanych próbach.

- **Jeden plik.** Powtórz dla 100 MiB, 1 GiB, 10 GiB i 50 GiB. Porównaj rozmiar rzeczywistych plików z rozmiarem wpisanym do raportu.
- **Wiele małych plików.** Użyj np. manifestu 100 plików po 1 MiB i ustawienia domyślnego jednej sesji. Raport ujmuje osobne fazy kopiowania na każdy plik oraz czas całej operacji z zatwierdzaniem.
- **Sesje równoległe.** Wyślij np. cztery różne pliki po 100 MiB najpierw z `--sessions 2`, potem z `--sessions 4`, w osobnych próbach. Nadawca zgłasza błąd, jeśli sesje nie nakładały się w oczekiwanej liczbie. Sprawdź również szczyt nakładania faz kopiowania. Przy zbyt krótkim kopiowaniu użyj większych plików.

Dla każdej próby podaj nową ścieżkę raportu na każdym hoście i nowy katalog odbioru. Pomiary 50 GiB mogą wymagać `--timeout SEKUNDY` po obu stronach, zwłaszcza przez Wi‑Fi. Domyślne okno wynosi cztery godziny od gotowości odbiorcy lub rozpoczęcia wysyłania. Silnik stosuje własne limity czasu I/O i negocjacji, niezależne od tego okna. W trybie interaktywnym odpowiadaj od razu na pytania skryptu.

## Anulowanie i wznowienie

Każda próba dotyczy jednego niepustego pliku. Dobierz rozmiar tak, aby nawet przy szybkim łączu zostało kilka sekund między progiem a zakończeniem. W tych próbach oba polecenia muszą mieć tę samą wartość `--scenario`. Zmieniaj nazwy raportów i katalogi po każdej próbie.

**Anulowanie.** W powyższych poleceniach dodaj `--scenario cancel` po obu stronach i `--at 50` u nadawcy. Nadawca wywoła funkcję anulowania sesji po przekroczeniu progu. Sprawdź stan `cancelled` u nadawcy, zakończenie sesji u odbiorcy i brak opublikowanego pliku docelowego. Odbiorca może zarejestrować przerwanie i zachować plik częściowy, co pojawi się w `receiver_partial_retained`. Pojawienie się pełnego pliku lub wygrana końca kopiowania nad anulowaniem oznacza nieudaną próbę. Powtórz z większym plikiem albo z niższym progiem i zapisz rzeczywisty moment.

**Przerwanie fizyczne i wznowienie.**

1. Uruchom oba polecenia z `--scenario resume`. Na nadawcy dodaj `--at 50`. W kolejnej próbie użyj `--at 90`.
2. Po komunikacie `Target reached. Disconnect the test link now.` odłącz kabel Ethernet albo rozłącz Wi‑Fi na jednym komputerze. Jeśli komunikat przyszedł za późno na szybkiej sieci, obserwuj także postęp po stronie odbiorcy i powtórz próbę z większym plikiem. Nie używaj funkcji anulowania w tym scenariuszu.
3. Poczekaj na `interrupted` po obu stronach. Zerwanie może ujawnić się dopiero po upłynięciu limitu czasu I/O. Ponownie podłącz to samo łącze, sprawdź adres i naciśnij Enter na nadawcy. Odbiorca musi zatwierdzić nowe żądanie wznowienia. Opcja `--approve` obejmuje także to żądanie.
4. Porównaj `offset_bytes` w drugiej parze prób w raportach. Rzeczywisty punkt wznowienia to `100 × offset_bytes / total_bytes`. Może różnić się od progu ze względu na opóźnienie reakcji, buforowanie, częstotliwość zdarzeń i zapis punktu kontrolnego. Dla celu 50% lub 90% zapisz rzeczywisty punkt i powtórz próbę, jeśli przekracza przyjętą tolerancję, np. ±5 p.p.
5. Zapisz liczbę bajtów dosłanych po wznowieniu i potwierdź zgodność SHA-256. Wznowienie zalicza się, gdy odebrano końcówkę po niezerowym przesunięciu, a pełny plik pasuje do manifestu.

Dla małej próby technicznej można dodać u nadawcy `--relay-cut`. Lokalny przekaźnik przekazuje zaszyfrowany strumień i rozłącza pierwsze TCP, gdy przekazana liczba bajtów w kierunku odbiorcy osiąga zadany procent rozmiaru pliku. Wtedy wznowienie startuje automatycznie. Narzut TLS i nagłówków sprawia, że próg jest przybliżony. Wyniki oznacz jako próbę z przekaźnikiem. W macierzy sprzętowej użyj fizycznego przerwania i bezpośredniego połączenia.

## Diagnostyka silnika

Opcja `--diagnostics` w poleceniach `send` i `receive` ustawia `ONYX_DIAGNOSTICS=1` dla silnika. Każdy plik otrzymuje wtedy w raporcie pole `diagnostics` z podziałem na przygotowanie (`prepare`), kopiowanie (`copy`) i finalizację (`finish`). Bez tej opcji silnik nie mierzy tych czasów. Tabela pomiarów ma stały rozmiar i jest zgłaszana raz, na końcu transferu. W trzech próbach po 1 GiB na wariant włączenie pomiaru nie zmieniło przepustowości ponad rozrzut wyników.

| Pole | Znaczenie |
| --- | --- |
| `network_read_wait`, `network_write_wait` | Oczekiwanie, aż gniazdo będzie gotowe do odczytu lub zapisu |
| `socket_read`, `socket_write` | Same wywołania systemowe gniazda |
| `tls_ms` | Szyfrowanie, obsługa rekordów i kopiowanie buforów: czas TLS bez czterech powyższych pozycji |
| `disk_read`, `disk_write`, `hash` | Odczyt, zapis i SHA-256 |
| `checkpoint`, `data_sync` | Cały punkt kontrolny i zawarta w nim synchronizacja danych. W fazie `copy` biegną równolegle z kopiowaniem. |
| `checkpoint_wait` | Czas, przez który kopiowanie czekało na poprzedni punkt kontrolny |
| `tcp` | Statystyki systemu dla połączenia w Windows i Linux: RTT, okno, retransmisje oraz czas ograniczenia przez odbiorcę, sieć i nadawcę. Opisują wysyłanie, więc czytaj je u nadawcy. |

Pozycje z polami `count`, `ms` i `longest_ms` podają liczbę operacji, łączny i najdłuższy czas. Niezależnie od tej opcji `copy_rate_mib_per_second` pokazuje przebieg prędkości w czasie, w co najwyżej 512 próbkach.

Gotowa procedura dla dwóch komputerów, z iperf3 i tabelą interpretacji, jest w [diagnostyce sieci lokalnej](lan-diagnostics.md).

## Odczyt wyników

| Metryka | Pole i zakres |
| --- | --- |
| Cały transfer | `operation_seconds` u nadawcy od pierwszego wywołania wysyłania do ostatniego zdarzenia terminalnego. Zawiera zestawienie połączenia, przygotowanie silnika, zatwierdzenia, weryfikację, a w scenariuszu wznowienia także przerwę. U odbiorcy licznik zaczyna się od pierwszego pasującego żądania. |
| Przesyłanie danych | `copy_engine_seconds` i `copy_mib_per_second` dla pliku od startu pętli kopiowania do ostatniego zdarzenia postępu. To czas aplikacyjnej fazy przesyłania przez sieć, wraz z pracą wykonywaną w tej pętli, np. TLS, odczytem lub zapisem, haszowaniem strumieniowym i punktami kontrolnymi. |
| Przepustowość zestawu | `completed_copy_mib_per_second` dzieli zaobserwowane bajty pełnych faz kopiowania przez sumę ich aktywnych przedziałów czasowych bez wielokrotnego liczenia nakładających się przedziałów. Przedziały pochodzą ze znaczników odbioru zdarzeń na danym hoście. Dla krótkich plików większe znaczenie mają opóźnienia dostarczania zdarzeń. |
| Przygotowanie i weryfikacja SHA-256 | `sha256_seconds` osobno dla każdego źródła w manifeście i dla każdego odebranego pliku w `destination_sha256`. Obejmuje niezależny odczyt i haszowanie. `post_copy_seconds` obejmuje końcowe operacje silnika, m.in. weryfikację, synchronizację dysku lub oczekiwanie na ACK. |
| CPU i RAM | `resources` po obu stronach. Próbki co ok. 100 ms dla drzewa backendu. `sampled_cpu_seconds` sumuje dostępne różnice czasów CPU, `mean_cpu_percent_one_core` liczy 100% jako jeden w pełni zajęty rdzeń, a `peak_total_rss_bytes` to najwyższa suma RSS w jednej próbce. Krótko żyjące procesy i szczyty mogą wypaść między próbkami. RSS może uwzględniać strony współdzielone na wielu procesach. Sampler odbiorcy obejmuje też oczekiwanie od gotowości, a niezależne haszowanie odbywa się poza oknem samplera. |
| Bajty po wznowieniu | `offset_bytes` to uzgodniony punkt wznowienia, a `payload_bytes_observed` drugiej fazy przy `payload_bytes_exact: true` to dokładne bajty danych pliku od tego punktu. Dla przerwanej fazy bez końcowego postępu ostatnia wartość jest dolną granicą widzianą przez dany proces. Te liczniki dotyczą danych pliku. Narzut TLS, TCP i retransmisje wymagają dodatkowych liczników sieciowych. |
| Zgodność SHA-256 | `integrity: true` u nadawcy potwierdza zgodność skrótu silnika z manifestem, a u odbiorcy dodatkowo zgodność skrótu ponownie odczytanego pliku i jego rozmiaru. Próba anulowania ma `integrity: null`. Błąd kończy polecenie z kodem innym niż zero. |

## Macierz i szablon raportu

Na każdym wariancie wykonaj próbę rozgrzewkową i co najmniej trzy zarejestrowane powtórzenia każdego scenariusza. Zapisz poszczególne pomiary i medianę dla danych porównywalnych. Zachowaj również raporty z nieudanych prób i przyczynę wykluczenia. Utrzymuj te same ustawienia akceptacji, rozmiary, liczbę sesji i zasady dotyczące cache.

| Kierunek | Łącze | 100 MiB | 1 GiB | 10 GiB | 50 GiB | Małe pliki | 2 / 4 sesje | Anulowanie | Wznowienie 50% / 90% |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| Windows → Windows | Ethernet | | | | | | | | |
| Windows → Windows | Wi‑Fi | | | | | | | | |
| Windows → Linux | Ethernet | | | | | | | | |
| Windows → Linux | Wi‑Fi | | | | | | | | |
| Linux → Windows | Ethernet | | | | | | | | |
| Linux → Windows | Wi‑Fi | | | | | | | | |

```text
Identyfikator próby / data / powtórzenie
Rewizja, build silnika
Nadawca / odbiorca · system, CPU, RAM, nośnik, system plików
Łącze · Ethernet lub Wi-Fi, prędkość, warunki, adresy testowe
Scenariusz · pliki, bajty, sesje, sposób zatwierdzania, stan cache

Wynik i ewentualny błąd
Raporty TX i RX oraz manifest
Czas kopiowania i średnia przepustowość [s, MiB/s] · TX / RX
Czas całej operacji [s] · TX / RX
Przygotowanie SHA-256 źródeł i weryfikacja plików docelowych [s]
CPU [s, % jednego rdzenia] i szczyt RSS [MiB] · TX / RX
Równoległe sesje i nakładające się fazy kopiowania · TX / RX
Anulowanie lub przerwanie · zadany próg, zaobserwowany postęp, stan końcowy
Wznowienie · offset [B i %], dosłane dane [B], czas przerwy jeśli zmierzony
Integralność · zgodne / niezgodne / nie dotyczy, manifest i skróty z raportu
```
