# Wydajność silnika ONYX Transfer

Dokument opisuje dwie serie zmian. Pierwsza usunęła uśpienia w transporcie TCP. Druga dotyczy długich transferów, wolniejszych dysków i wielu małych plików. Wszystkie pomiary wykonano na jednym komputerze, przez loopback albo wirtualną sieć WSL2. Przepustowość w fizycznej sieci LAN pozostaje niezmierzona. Służy do tego [procedura dla dwóch komputerów](lan-diagnostics.md).

# Seria 1: transport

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
- **Postęp.** Wywołania aktualizacji postępu zajmowały około 1–1,5 ms na 100 MiB po stronie odbiorcy. Prędkość była wtedy średnią od początku fazy kopiowania. Seria 2 zmieniła ją na prędkość z ostatnich 5 sekund. Dotyczy kopiowania danych. Silnik wysyła zdarzenia okresowe co najmniej 250 ms od poprzedniego zdarzenia okresowego i osobne zdarzenie końca fazy.

### Bufory

Trzy instrumentowane próby na wariant na Windows loopback dały 142,0 MiB/s przy buforze aplikacji 64 KiB i 139,3 MiB/s przy 256 KiB po stronie nadawcy. Większy bufor zmniejszył liczbę odczytów źródła z 1600 do 400, a odbiorca w obu wariantach wykonał 6400 zapisów. Po tej serii w kodzie pozostało 64 KiB. Seria 2 zmieniła sposób zapisu u odbiorcy i rozmiar bufora.

Wymuszenie `SO_SNDBUF` i `SO_RCVBUF` po 1 MiB na obu końcach dało 156,3 MiB/s w tej serii. Rozrzut w oddzielnej serii bez wymuszania obejmował także wyniki powyżej tej wartości. Po tej serii o rozmiarze buforów decydował system. Seria 2 wprowadziła stały bufor wysyłania w Windows. Pomiary RSS obejmują pamięć procesów, a bufory TCP są przydzielane przez jądro.

## Zmiany w silniku

- `session.rs` wykonuje nieblokujący odczyt lub zapis, a po `WouldBlock` czeka na gotowość we właściwym kierunku. Biblioteka `polling` obsługuje IOCP na Windows, epoll na Linux i kqueue na macOS. Każdy transport ma własny poller. Ponowienia korzystają z jednego terminu dla danej operacji, a anulowanie wybudza poller i zamyka połączenie w obu kierunkach. Częściowe operacje nadal przechodzą przez istniejący strumień rustls TLS 1.3. [Dokumentacja polling](https://docs.rs/polling/latest/polling/)
- `resume_store.rs` zapisuje zserializowany manifest, synchronizuje plik tymczasowy i atomowo podmienia poprzedni manifest, po czym wykonuje synchronizację katalogu na Unix. Na Windows podmiana korzysta z istniejącej blokady limitów, ponieważ odczyt starego manifestu podczas sprawdzania limitów powodował sporadyczne błędy dostępu podczas równoległego odbioru. Synchronizacja pliku tymczasowego odbywa się przed zajęciem blokady na potrzeby podmiany checkpointu.
- `resume_transfer.rs` zwalnia blokadę wpisu po zakończeniu operacji na plikach i przed odpowiedzią końcową. Pozwala to od razu przetworzyć ponowione żądanie wznowienia lub odtworzenia potwierdzenia.
- Dane są synchronizowane przed publikacją manifestu punktu kontrolnego. Obecne odstępy między punktami opisuje seria 2. Przy wykrytym zerwaniu połączenia odbiorca próbuje dodatkowo zapisać ostatni poprawny offset. Odbiorca sprawdza SHA-256 strumienia oraz odczytanego pliku przed publikacją.

## Weryfikacja

Testy wydania release sprawdziły timeout odczytu i zapisu, obudzenie zablokowanego odczytu po anulowaniu, izolację sesji oraz koordynację zapisu checkpointu z odczytem manifestu na Windows. Silnik zaliczył 24 testy na Windows i 23 na Linux pod WSL2. Clippy na Windows przeszedł z `--all-targets -- -D warnings`. Weryfikacja uruchomieniowa objęła Windows i Linux, a transport na macOS korzysta z implementacji kqueue biblioteki `polling`.

Benchmark anulowania zakończył sesję bez publikacji pliku. W próbie z przekaźnikiem zrywającym TCP nadawca i odbiorca wznowili transfer od 52 346 880 bajtów. Wysłanie pozostałych 52 510 720 bajtów dało plik zgodny z manifestem.

Wszystkie 27 testów backendu na Windows przeszło z końcowym buildem release. Obejmowały m.in. przerwanie transferu, wznowienie po restarcie i odtworzenie utraconego potwierdzenia po restarcie obu stron. Kontrola procesów po próbach wykazała zero pozostałych procesów testowych silnika na Windows i w Fedora WSL2.

# Seria 2: długie transfery, dysk i małe pliki

## Stanowisko

Porównano rewizję `bf5d654` (silnik i backend) z wersją po zmianach, na tym samym komputerze i tych samych danych, w naprzemiennych próbach. Odbiorca w WSL2 zapisywał na ext4. Ograniczone łącza emulował `tc netem`, a wolny dysk `dm-delay`. Tabele podają mediany, a w nawiasach najmniejszy i największy wynik. Goodput to rozmiar danych podzielony przez czas całej operacji u nadawcy, razem z haszowaniem źródła, zatwierdzaniem i weryfikacją.

## Wyniki

| Scenariusz | Wersja | Próby udane | Kopiowanie [MiB/s] | Goodput [MiB/s] | Operacja [s] | CPU TX / RX [s] | Szczyt RSS TX / RX [MiB] |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Loopback, 100 MiB | Przed | 5/5 | 130,5 (118–142) | 77,1 | 1,30 | 0,72 / 1,03 | 94 / 105 |
| | Po | 5/5 | 200,0 (188–207) | 108,5 | 0,92 | 0,75 / 0,75 | 94 / 98 |
| Loopback, 1 GiB | Przed | 5/5 | 168,9 (136–178) | 110,9 | 9,24 | 4,30 / 6,84 | 94 / 98 |
| | Po | 5/5 | 264,3 (228–265) | 150,0 | 6,83 | 4,41 / 5,42 | 94 / 98 |
| Loopback, 4 × 100 MiB, 4 sesje | Przed | 5/5 | 441,5 (407–457) | 272,3 | 1,47 | 2,62 / 9,45 | 137 / 109 |
| | Po | 5/5 | 595,2 (556–673) | 355,6 | 1,12 | 2,98 / 4,09 | 138 / 109 |
| Loopback, 100 × 1 MiB | Przed | 3/3 | — | 5,6 | 17,81 | 5,22 / 6,58 | 94 / 106 |
| | Po | 3/3 | — | 14,7 | 6,80 | 3,69 / 5,12 | 94 / 100 |
| Loopback, 100 × 1 MiB, 4 sesje | Przed | 4/4 | — | 13,4 | 7,48 | 5,31 / 12,94 | 139 / 111 |
| | Po | 4/4 | — | 30,5 | 3,27 | 4,50 / 5,97 | 139 / 111 |
| Windows → WSL2, 100 MiB | Przed | 5/5 | 127,9 (123–139) | 70,4 | 1,42 | 0,69 / 0,61 | 93 / 77 |
| | Po | 5/5 | 188,0 (178–214) | 101,6 | 0,98 | 0,69 / 0,50 | 93 / 78 |
| Windows → WSL2, 1 GiB | Przed | 5/5 | 146,9 (141–149) | 96,0 | 10,67 | 5,75 / 6,16 | 93 / 77 |
| | Po | 5/5 | 227,6 (224–233) | 139,4 | 7,34 | 5,48 / 5,39 | 93 / 78 |
| Windows → WSL2, 4 × 100 MiB, 4 sesje | Przed | 5/5 | 266,7 (244–308) | 175,4 | 2,28 | 3,95 / 5,09 | 137 / 78 |
| | Po | 5/5 | 419,7 (388–442) | 264,0 | 1,51 | 3,38 / 3,28 | 137 / 79 |
| Windows → WSL2, 100 × 1 MiB | Przed | 3/3 | — | 3,9 | 25,72 | 5,55 / 3,29 | 93 / 77 |
| | Po | 3/3 | — | 10,6 | 9,45 | 3,95 / 2,69 | 94 / 78 |
| Windows → WSL2, 100 × 1 MiB, 4 sesje | Przed | 2/4 | — | 10,1 | 9,94 | 6,98 / 4,84 | 142 / 78 |
| | Po | 4/4 | — | 21,3 | 4,69 | 4,81 / 3,09 | 143 / 80 |

Dla małych plików pominięto przepustowość kopiowania. Faza kopiowania trwa tam kilka milisekund, więc o wyniku decyduje opóźnienie zdarzeń. Obie nieudane próby zakończył fałszywy konflikt blokad opisany niżej.

Wolny dysk u odbiorcy, 1 GiB, Windows → WSL2, łącze ograniczone do 1 Gbit/s z RTT 1 ms, po 3 próby:

| Dodatkowe opóźnienie dysku | Kopiowanie przed [MiB/s] | Kopiowanie po [MiB/s] | Goodput przed / po [MiB/s] |
| --- | ---: | ---: | ---: |
| Brak | 108,5 (88–109) | 118,3 (118–119) | 79,2 / 87,1 |
| Zapis 4 ms, synchronizacja 12 ms | 37,0 (32–47) | 118,9 (119–119) | 32,7 / 85,8 |
| Zapis 10 ms, synchronizacja 40 ms | 22,1 (22–22) | 115,0 (114–117) | 20,0 / 79,5 |

Na łączu ograniczonym do 1 Gbit/s, 300 Mbit/s albo 100 Mbit/s, z szybkim dyskiem i sprawnym doborem bufora w Windows, obie wersje osiągały prędkość łącza. Przy losowej utracie 0,5% pakietów (300 Mbit/s, RTT 5 ms, 10 prób) różnica mieściła się w rozrzucie: 19,9 MiB/s (9–33) przed i 21,1 MiB/s (14–33) po zmianach.

## Wąskie gardła i zmiany

- **Punkty kontrolne.** Kopiowanie stało, dopóki dysk nie zapisał danych, manifestu i katalogu, czyli 128 razy na 1 GiB. Teraz punkt zapisuje osobny wątek, najwyżej jeden naraz. Gdy zapis trwa krócej niż sekundę, ale nie nadąża za siecią, dopuszczalny odstęp rośnie z 8 do 64 MiB. Na nośniku o wolnym zapisie pozostaje 8 MiB. Stały odstęp 64 MiB przerwał próbę na dysku ograniczonym do 2 MiB/s, bo jedna synchronizacja trwała dłużej niż limit 30 s u nadawcy. Z odstępem dobieranym do dysku próba się udała.
- **Zapis danych.** Odbiorca zapisywał każdy rekord TLS osobno, po najwyżej 16 KiB. Teraz zbiera do 256 KiB, ale nie dłużej niż 100 ms. Liczba zapisów na 1 GiB spadła z 65 536 do 4096.
- **Bufor wysyłania w Windows.** Automatyczny dobór bufora czasem nie działa. Połączenie utrzymuje wtedy w drodze około 128 KiB i prędkość spada wraz z opóźnieniem. W tym stanie zwykłe połączenie TCP, bez ONYX, osiągało 61 MiB/s (1 Gbit/s, RTT 1 ms), 17 MiB/s (300 Mbit/s, 5 ms) i 3,3 MiB/s (300 Mbit/s, 35 ms). Z buforem 4 MiB było to 118,6, 35,4 i 33,4 MiB/s. Stan pojawiał się i znikał sam, a jego przyczyna nie jest znana. Nadawca w Windows ustawia teraz 4 MiB. W Linux jawny rozmiar wyłączyłby działający dobór automatyczny, więc nic się tam nie zmienia. Nowej wersji silnika nie udało się zmierzyć w czasie występowania tego stanu.
- **Małe pliki.** `TCP_NODELAY` usuwa oczekiwanie na opóźnione potwierdzenie. Decyzja użytkownika jest sprawdzana co 10 ms zamiast 100 ms. Pliki krótsze niż 8 MiB nie mają pośredniego punktu kontrolnego.
- **Odczyt manifestów.** Parser JSON czytał plik po jednym bajcie. Przegląd magazynu z 512 potwierdzeniami trwał 2,2 s, a teraz 0,5 s. Odbywa się po każdej sesji.
- **Historia w SQLite.** Zamknięcie ostatniego połączenia usuwało dziennik WAL po każdym zapisie. Backend trzyma teraz jedno bezczynne połączenie. Zapis stanu transferu skrócił się z 9,6 do 3,0 ms, przy niezmienionych gwarancjach trwałości.
- **Prędkość i ETA.** Średnia od początku transferu długo ukrywała zmianę prędkości. Po spadku łącza z 300 do 100 Mbit/s mediana błędu ETA wynosiła 25%. Prędkość z ostatnich 5 s dała na tym samym przebiegu 0%. Ostatnie zdarzenie nadal podaje średnią całego kopiowania.

Pozostałe warstwy nie ograniczają transferu. Migawka stanu z 65 transferami ma 46 KiB, a jej zbudowanie zajmuje 0,4 ms. Wyrenderowanie listy transferów w Node trwa 0,4–0,6 ms, najwyżej 4 razy na sekundę na transfer.

## Poprawione błędy

- **Fałszywe „Partial transfer is already in use”.** Transfery dzielą 4096 plików blokad. Dwa różne transfery z tym samym plikiem wykluczały się wzajemnie. Przy 100 plikach w 4 sesjach dotyczyło to około 8% prób po każdej stronie. W jednym procesie takie transfery współdzielą teraz blokadę, a nadawca losuje nowy identyfikator.
- **Odrzucenie połączenia w czasie przeglądu magazynu.** Przegląd na chwilę blokuje każdy wpis. Połączenie, które trafiło na ten moment, było odrzucane. Silnik czeka teraz do 1 s na zwolnienie wpisu. Z tego powodu testy wznowienia zawodziły w około połowie uruchomień, także przed zmianami.

## Trwałość i wznowienie

Manifest nadal powstaje dopiero po synchronizacji danych. Przy zerwaniu połączenia odbiorca zapisuje dokładny offset. Zmienia się ilość danych do ponownego przesłania po awarii procesu lub zasilania. Dawniej było to około 8 MiB. Teraz jest to zwykle do 16 MiB, a najwyżej około 128 MiB na dysku, który nie nadąża za siecią. W sześciu próbach z zabiciem procesu odbiorcy w trakcie transferu 1 GiB wznowienie wymagało ponownego przesłania 3–11 MiB, a SHA-256 za każdym razem się zgadzał.

## Czego nie zmieniono

- Nadawca haszuje cały plik przed ofertą, a odbiorca czyta go ponownie po zapisie. To razem około 3 s na 1 GiB. Usunięcie tych kroków wymaga zmiany protokołu albo osłabienia weryfikacji.
- Większy bufor odczytu z gniazda dał 0–9%, a bufor kopiowania 1 MiB około 4%.
- `sha2` 0.10 nie używa sprzętowego SHA-256 na Apple Silicon bez dodatkowej funkcji `asm`. Nie było komputera Mac do pomiaru.

## Weryfikacja

- Silnik: 40 testów na Windows i 39 na Linux pod WSL2. Clippy na Windows przeszedł z `--all-targets -- -D warnings`.
- Backend: 52 testy na Windows z końcowym silnikiem. Testy wznowienia powtórzono dodatkowo cztery razy, bez błędu.
- Frontend: 7 testów i kontrola typów.
- Wszystkie ukończone transfery w benchmarkach zgadzały się z manifestem SHA-256.
- Nie sprawdzono macOS ani kierunku Linux → Windows między systemami. Drugi z nich blokowała zapora Windows.
