"""Periods for the statistics of the local transfer history."""

from datetime import UTC, date, datetime, time, timedelta

DAYS = {"today": 1, "week": 7, "month": 30}
# A longer period has one value per month.
MAX_DAYS = 62


def day_start(day):
    """Return the beginning of a day of the local calendar as a stored time."""
    return datetime.combine(day, time.min).astimezone(UTC).isoformat()


def local_day(stored):
    return datetime.fromisoformat(stored).astimezone().date()


def periods(first, last, bucket):
    """Return the name of every period, also of those without a transfer."""
    if bucket == "hour":
        return [f"{first.isoformat()}T{hour:02}" for hour in range(24)]
    if bucket == "day":
        return [
            (first + timedelta(days=number)).isoformat()
            for number in range((last - first).days + 1)
        ]
    names = []
    year, month = first.year, first.month
    while (year, month) <= (last.year, last.month):
        names.append(f"{year:04}-{month:02}")
        year, month = (year + 1, 1) if month == 12 else (year, month + 1)
    return names


def get_statistics(database, name, first=None, last=None):
    today = date.today()
    if name == "custom":
        if first is None or last is None or first > last:
            raise ValueError("Choose a start date that is not after the end date.")
        # Nothing has finished after today.
        last = min(last, max(first, today))
    elif name == "all":
        stored = database.first_transfer_time()
        first, last = (min(local_day(stored), today) if stored else today), today
    else:
        first, last = today - timedelta(days=DAYS[name] - 1), today

    days = (last - first).days + 1
    bucket = "hour" if days == 1 else "day" if days <= MAX_DAYS else "month"
    try:
        since, until = day_start(first), day_start(last + timedelta(days=1))
    except (OverflowError, OSError) as error:
        # The system does not know the time zone of such a distant date.
        raise ValueError("Choose a later start date.") from error
    result = database.get_statistics(since, until, bucket)
    known = {item["period"]: item for item in result["series"]}
    empty = {"sent": 0, "received": 0, "completed": 0, "failed": 0, "cancelled": 0}
    result["series"] = [
        known.get(period) or {"period": period} | empty
        for period in periods(first, last, bucket)
    ]
    return result | {
        "range": name, "bucket": bucket, "first": first.isoformat(), "last": last.isoformat(),
    }
