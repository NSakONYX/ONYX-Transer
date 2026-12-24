import errno
import os
from contextlib import contextmanager

if os.name == "nt":
    import msvcrt
else:
    import fcntl


class ProfileInUseError(RuntimeError):
    pass


@contextmanager
def lock_profile(directory):
    directory.mkdir(parents=True, exist_ok=True, mode=0o700)

    # Keep the same lock file across launches. Closing the handle releases it.
    with (directory / "backend.lock").open("a+b") as lock_file:
        try:
            if os.name == "nt":
                lock_file.seek(0)
                msvcrt.locking(lock_file.fileno(), msvcrt.LK_NBLCK, 1)
            else:
                fcntl.flock(lock_file.fileno(), fcntl.LOCK_EX | fcntl.LOCK_NB)
        except OSError as error:
            if error.errno in (errno.EACCES, errno.EAGAIN):
                raise ProfileInUseError(
                    f"Data directory already in use: {directory}"
                ) from error
            raise

        yield
