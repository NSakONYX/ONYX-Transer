# Diagnostyka wolnego transferu między dwoma komputerami

Na początek wystarczy **ONYX Link** w szczegółach sparowanego urządzenia: [mierzy opóźnienie i prędkość połączenia oraz dysk tego komputera](usage.md#check-a-connection-with-onyx-link) bez dodatkowych programów. Poniższa procedura jest dokładniejsza i porównuje ONYX Transfer z niezależnym narzędziem.

Procedura odpowiada na pytanie, co ogranicza transfer w sieci lokalnej: sieć, dysk, procesor czy sam program. Zakłada Windows jako nadawcę i Fedorę jako odbiorcę. Zajmuje około 20 minut. Pomiary przez `localhost` albo WSL2 nie zastępują tej próby, bo ruch nie przechodzi wtedy przez kartę sieciową.

W przykładach `192.168.1.20` to adres odbiorcy, a `SENDER_FP` i `RECEIVER_FP` to odciski urządzeń.

## 1. Przygotowanie

1. Na obu komputerach użyj tej samej rewizji repozytorium i zbuduj silnik zgodnie z sekcją „Stanowisko” w [instrukcji pomiarów](benchmarks.md). Zamknij aplikację ONYX Transfer, ponieważ zajmuje port 7878.
2. Zainstaluj iperf3. W Fedorze służy do tego `sudo dnf install iperf3`. Dla Windows projekt iperf3 nie wydaje własnych plików binarnych, więc wybierz zaufaną kompilację i sprawdź jej sumę kontrolną.
3. Zapisz, jak połączone są oba komputery.

**Windows PowerShell**

```powershell
Get-NetAdapter | Where-Object Status -eq Up | Format-Table Name, InterfaceDescription, LinkSpeed
netsh wlan show interfaces
ping -n 50 192.168.1.20
```

**Fedora**

```sh
ip -brief address
nmcli device status
iw dev                # nazwa karty Wi-Fi
iw dev wlp1s0 link    # pasmo, sygnał i prędkość, z nazwą z poprzedniego polecenia
```

Zanotuj pasmo, siłę sygnału, prędkość łącza oraz średni i największy czas odpowiedzi `ping`. Jeżeli oba komputery korzystają z tego samego punktu dostępowego Wi‑Fi, każdy pakiet zajmuje pasmo radiowe dwa razy. Osiągalna przepustowość to wtedy najwyżej około połowa tej dla jednego komputera.

## 2. Sama sieć, czyli iperf3

W Fedorze uruchom serwer. Jeśli zapora blokuje połączenia, otwórz porty tymczasowo. Reguły znikną po `sudo firewall-cmd --reload`.

```sh
sudo firewall-cmd --add-port=5201/tcp --add-port=7878/tcp
iperf3 -s
```

W Windows wykonaj po kolei trzy próby.

```powershell
iperf3 -c 192.168.1.20 -t 30          # Windows → Fedora, jedno połączenie
iperf3 -c 192.168.1.20 -t 30 -P 4     # Windows → Fedora, cztery połączenia
iperf3 -c 192.168.1.20 -t 30 -R       # Fedora → Windows
```

Z wiersza `receiver` zapisz wynik. iperf3 podaje megabity, a ONYX mebibajty na sekundę: `MiB/s = Mbit/s ÷ 8,39`. Wynik 100 Mbit/s odpowiada więc około 11,9 MiB/s.

## 3. ONYX z diagnostyką

Sparuj profile testowe i przygotuj dane według [instrukcji pomiarów](benchmarks.md). Najlepiej użyj pliku, który przesyłał się wolno, a jeśli to niemożliwe, wygeneruj plik 1 GiB. Najpierw uruchom odbiorcę, potem nadawcę.

**Fedora**

```sh
python -m benchmarks --profile ../onyx-bench/rx receive ../onyx-bench/1g.json ../onyx-bench/lan-r01 --peer SENDER_FP --report ../onyx-bench/lan-r01-rx.json --approve --diagnostics
```

**Windows PowerShell**

```powershell
python -m benchmarks --profile ../onyx-bench/tx send ../onyx-bench/1g.json ../onyx-bench/data-1g --peer RECEIVER_FP --address 192.168.1.20:7878 --report ../onyx-bench/lan-r01-tx.json --diagnostics
```

Wykonaj trzy próby, za każdym razem z nową nazwą katalogu i raportu. Po każdej powtórz pierwszą próbę iperf3, ponieważ warunki w sieci Wi‑Fi się zmieniają. Do porównania z poprzednią wersją silnika dodaj po stronie nadawcy globalne `--engine ŚCIEŻKA` do starszego pliku. Obie wersje używają tego samego protokołu. Próby starej i nowej wersji wykonuj na przemian.

Najważniejsze pola wypisze na każdym komputerze polecenie:

```sh
python -c "import json,sys; [print(json.dumps({k: a.get(k) for k in ('copy_mib_per_second','copy_rate_mib_per_second','diagnostics')}, indent=1)) for a in json.load(open(sys.argv[1], encoding='utf-8'))['attempts']]" ../onyx-bench/lan-r01-tx.json
```

## 4. Odczyt wyniku

Porównaj `copy_mib_per_second` z wynikiem iperf3 dla jednego połączenia. Potem sprawdź, na co silnik czekał w fazie `copy`. Czasy odnoś do `copy.ms`.

| Obserwacja | Co ogranicza transfer | Następny krok |
| --- | --- | --- |
| iperf3 jest równie wolny jak ONYX | Sieć | Powtórz obie próby po kablu. Sprawdź pasmo, sygnał i sterownik karty. |
| Jedno połączenie iperf3 jest wolne, a cztery razem są wyraźnie szybsze | Limit pojedynczego połączenia, np. bufor wysyłania albo straty pakietów | Porównaj `tcp` u nadawcy z dwoma następnymi wierszami. |
| Nadawca: długi `network_write_wait` i `tcp.sender_limited_ms`. Odbiorca: długi `network_read_wait` | Za mały bufor wysyłania w systemie nadawcy | Tak zachowuje się wersja bez stałego bufora w Windows. Porównaj ją z bieżącą. |
| Nadawca: długi `tcp.network_limited_ms` i duże `bytes_retransmitted` | Straty lub przeciążenie w sieci | Powtórz po kablu. |
| Nadawca: długi `tcp.receiver_limited_ms`. Odbiorca: długi `disk_write` lub `checkpoint_wait` | Dysk odbiorcy | Wybierz katalog odbioru na innym dysku. Sprawdź, czy skanuje go antywirus. |
| Długi `disk_read` u nadawcy | Dysk nadawcy | Skopiuj plik na lokalny SSD, poza OneDrive i dyski sieciowe. |
| `hash` i `tls_ms` zajmują razem większość czasu | Procesor | Sprawdź obciążenie i plan zasilania. |
| W `copy_rate_mib_per_second` wartość `last_quarter_mean` jest dużo niższa od `first_quarter_mean` | Spadek w trakcie transferu: przepełniona pamięć podręczna SSD, przegrzewanie albo zmiana warunków Wi‑Fi | Porównaj, czy w tym czasie rósł `disk_write`, czy oczekiwanie na sieć. |

`checkpoint` i `data_sync` w fazie `copy` biegną równolegle z kopiowaniem. Kopiowanie opóźnia dopiero `checkpoint_wait`. `tcp` opisuje dane wysyłane przez dany komputer, więc czytaj je u nadawcy. Na macOS pole `tcp` nie występuje.

Do zgłoszenia problemu dołącz oba raporty JSON, wyniki iperf3 oraz informacje z kroku 1. Raporty zawierają nazwy plików, adresy w sieci lokalnej i odciski urządzeń.
