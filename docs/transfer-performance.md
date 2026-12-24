# Wydajność silnika ONYX Transfer

## Stanowisko

Porównano rewizję `d0f946c` z wersją zoptymalizowaną przy użyciu `python -m benchmarks` i binariów zbudowanych przez `cargo build --locked --release` (Rust 1.99.0). Scenariusze obejmowały jeden plik 100 MiB i cztery różne pliki po 100 MiB w czterech sesjach. Kolejne próby korzystały z tych samych plików losowych poza OneDrive, rozgrzanego cache źródła, nowych katalogów docelowych i opcji `--approve`. Odbiorca niezależnie odczytywał gotowe pliki i porównywał ich rozmiary oraz SHA-256 z manifestem.

Oba stanowiska działały na jednym komputerze z Ryzenem 5 5600H, Windows 11 Home (build 26300) i SSD Samsung NVMe. Próby lokalne używały Windows loopback oraz NTFS na obu końcach. Druga seria używała Windows jako nadawcy i Fedora 44 pod WSL2 jako odbiorcy, z ruchem przez wirtualny interfejs `eth0` i zapisem na ext4. To pomiary lokalne i wirtualne. Zgłoszone 1,5–2 MiB/s na fizycznym łączu Windows → Fedora wymaga osobnego pomiaru na dwóch hostach.

## Wyniki

Mediany udanych prób. TX oznacza nadawcę, a RX odbiorcę. Przepustowość dotyczy fazy kopiowania i uwzględnia nakładanie się sesji. Czas operacji pochodzi ze zdarzeń benchmarku i obejmuje wszczęcie transferu, akceptację i finalizację. CPU to próbki łącznego czasu procesora backendu i silnika, a RAM to próbkowany szczyt sumy RSS po danej stronie. Okno próbkowania RX zaczyna się od gotowości odbiorcy.

| Środowisko i liczba sesji | Wariant | Próby udane | Kopiowanie TX / RX [MiB/s] | Operacja TX / RX [s] | CPU TX / RX [s] | Szczyt RSS TX / RX [MiB] |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| Windows loopback, 1 | Bazowy | 4/4 | 44,0 / 44,0 | 2,87 / 2,59 | 0,80 / 0,97 | 77,3 / 81,7 |
| Windows loopback, 1 | Końcowy | 4/4 | 173,1 / 173,1 | 1,17 / 0,97 | 0,57 / 0,85 | 77,4 / 81,8 |
| Windows loopback, 4 | Bazowy | 0/2 | — | — | — | — |
| Windows loopback, 4 | Bazowy z blokadą podmiany manifestu | 3/3 | 136,1 / 114,8 | 3,62 / 4,56 | 3,48 / 5,23 | 120,2 / 92,4 |
| Windows loopback, 4 | Końcowy | 4/4 | 360,8 / 360,8 | 1,70 / 2,51 | 2,75 / 4,60 | 120,6 / 92,3 |
| Windows → Fedora WSL2, 1 | Bazowy | 4/4 | 57,9 / 58,0 | 2,42 / 2,11 | 0,89 / 0,59 | 77,2 / 72,9 |
| Windows → Fedora WSL2, 1 | Końcowy | 4/4 | 125,5 / 126,0 | 1,41 / 1,14 | 0,87 / 0,62 | 77,1 / 72,9 |
| Windows → Fedora WSL2, 4 | Bazowy | 4/4 | 189,5 / 187,7 | 2,83 / 2,63 | 3,54 / 3,19 | 120,2 / 73,7 |
| Windows → Fedora WSL2, 4 | Końcowy | 4/4 | 258,7 / 247,5 | 2,34 / 2,22 | 3,97 / 3,68 | 120,3 / 73,8 |

Obie bazowe próby czterech sesji Windows przerwał błąd `ERROR_ACCESS_DENIED` przy podmianie manifestu. Wariant kontrolny z samą blokadą podmiany nadal usypiał transport przy `WouldBlock` i zapisywał JSON przez `to_writer`. Służy jako dodatkowy punkt odniesienia dla działających czterech sesji.

W serii WSL2 buildy bazowy i końcowy uruchamiano naprzemiennie. Dla czterech sesji przepustowość nadawcy wynosiła 161–294 MiB/s w bazie oraz 213–291 MiB/s po zmianach. W tym scenariuszu obie strony wykorzystały więcej czasu CPU w krótszej operacji. Raporty JSON, logi i wyniki instrumentacji zapisano w `%TEMP%\onyx-transfer-perf-20261224`. Procedura uruchamiania benchmarków jest opisana w [instrukcji pomiarów](benchmarks.md).

## Wąskie gardła

- **Oczekiwanie na TCP.** W trzech instrumentowanych próbach Windows loopback nadawca wykonywał 195–230 uśpień na plik 100 MiB. Zajęły 2,01–2,38 s po stronie nadawcy i 1,69–2,05 s po stronie odbiorcy. Te dwa czasy nakładają się. Wariant zmieniający wyłącznie oczekiwanie na gniazdo podniósł medianę przepustowości jednej sesji z 44,0 do 130,7 MiB/s.
- **Checkpointy i metadane.** Odbiorca wykonywał 13 checkpointów na 100 MiB. Mediana łącznego kosztu na Windows spadła z 230 do 173 ms w trzech instrumentowanych próbach na wariant. Sama synchronizacja danych zajmowała 112–113 ms według median. Kodowanie i zapis wszystkich 15 manifestów odbiorcy, łącznie z rozpoczęciem i finalizacją, spadły z 76,6 do 3,1 ms dzięki zebraniu całego JSON przed wywołaniem `write_all`. Linux synchronizuje także katalog po podmianie manifestu.
- **TLS, SHA-256 i zapis danych.** Kopiowanie przenosiło dane przez ten sam strumień rustls we wszystkich wariantach. Instrumentacja rozdzielała oczekiwanie na TCP, wywołania gniazda i czas całego odczytu lub zapisu przez TLS. Strumieniowe haszowanie 100 MiB zajmowało po około 0,11–0,12 s po każdej stronie. Bazowy odbiorca wykonał 6400 zapisów danych, które łącznie zajęły około 0,17–0,19 s. Końcowy odczyt i ponowne haszowanie odebranego pliku zajęły około 0,14–0,18 s. To czasy ścienne poszczególnych operacji. Czas operacji zagnieżdżonych, np. synchronizacji danych w checkpoincie, zawiera się w wyniku operacji nadrzędnej.
- **Postęp.** Wywołania aktualizacji postępu zajmowały około 1–1,5 ms na 100 MiB po stronie odbiorcy. Prędkość to średnia w bajtach na sekundę od początku bieżącej fazy kopiowania, z pominięciem już zweryfikowanego prefiksu. ETA dzieli pozostałe bajty przez tę prędkość. Dotyczy kopiowania danych. Silnik wysyła zdarzenia okresowe co najmniej 250 ms od poprzedniego zdarzenia okresowego i osobne zdarzenie końca fazy.

### Bufory

Trzy instrumentowane próby na wariant na Windows loopback dały 142,0 MiB/s przy buforze aplikacji 64 KiB i 139,3 MiB/s przy 256 KiB po stronie nadawcy. Większy bufor zmniejszył liczbę odczytów źródła z 1600 do 400, a odbiorca w obu wariantach wykonał 6400 zapisów. W kodzie produkcyjnym pozostało 64 KiB.

Wymuszenie `SO_SNDBUF` i `SO_RCVBUF` po 1 MiB na obu końcach dało 156,3 MiB/s w tej serii. Rozrzut w oddzielnej serii bez wymuszania obejmował także wyniki powyżej tej wartości. Ustawienia produkcyjne korzystają z doboru buforów przez system. Pomiary RSS obejmują pamięć procesów, a bufory TCP są przydzielane przez jądro.

## Zmiany w silniku

- `session.rs` wykonuje nieblokujący odczyt lub zapis, a po `WouldBlock` czeka na gotowość we właściwym kierunku. Biblioteka `polling` obsługuje IOCP na Windows, epoll na Linux i kqueue na macOS. Każdy transport ma własny poller. Ponowienia korzystają z jednego terminu dla danej operacji, a anulowanie wybudza poller i zamyka połączenie w obu kierunkach. Częściowe operacje nadal przechodzą przez istniejący strumień rustls TLS 1.3. [Dokumentacja polling](https://docs.rs/polling/latest/polling/)
- `resume_store.rs` zapisuje zserializowany manifest, synchronizuje plik tymczasowy i atomowo podmienia poprzedni manifest, po czym wykonuje synchronizację katalogu na Unix. Na Windows podmiana korzysta z istniejącej blokady limitów, ponieważ odczyt starego manifestu podczas sprawdzania limitów powodował sporadyczne błędy dostępu podczas równoległego odbioru. Synchronizacja pliku tymczasowego odbywa się przed zajęciem blokady na potrzeby podmiany checkpointu.
- `resume_transfer.rs` zwalnia blokadę wpisu po zakończeniu operacji na plikach i przed odpowiedzią końcową. Pozwala to od razu przetworzyć ponowione żądanie wznowienia lub odtworzenia potwierdzenia.
- Punkty kontrolne nadal przypadają na pierwszy fragment i kolejne przyrosty 8 MiB. Dane są synchronizowane przed publikacją manifestu. Po nagłej awarii wznowienie od ostatniego zapisanego punktu może wymagać ponownego przesłania do około 8 MiB plus maksymalnie jednego odczytu bufora 64 KiB. Przy wykrytym zerwaniu połączenia odbiorca próbuje dodatkowo zapisać ostatni poprawny offset. Odbiorca sprawdza SHA-256 strumienia oraz odczytanego pliku przed publikacją.

## Weryfikacja

Testy wydania release sprawdziły timeout odczytu i zapisu, obudzenie zablokowanego odczytu po anulowaniu, izolację sesji oraz koordynację zapisu checkpointu z odczytem manifestu na Windows. Silnik zaliczył 24 testy na Windows i 23 na Linux pod WSL2. Clippy na Windows przeszedł z `--all-targets -- -D warnings`. Weryfikacja uruchomieniowa objęła Windows i Linux, a transport na macOS korzysta z implementacji kqueue biblioteki `polling`.

Benchmark anulowania zakończył sesję bez publikacji pliku. W próbie z przekaźnikiem zrywającym TCP nadawca i odbiorca wznowili transfer od 52 346 880 bajtów. Wysłanie pozostałych 52 510 720 bajtów dało plik zgodny z manifestem.

Wszystkie 27 testów backendu na Windows przeszło z końcowym buildem release. Obejmowały m.in. przerwanie transferu, wznowienie po restarcie i odtworzenie utraconego potwierdzenia po restarcie obu stron. Kontrola procesów po próbach wykazała zero pozostałych procesów testowych silnika na Windows i w Fedora WSL2.
