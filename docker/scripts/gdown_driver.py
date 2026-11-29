"""File-only gdown adapter. Stdout carries tagged JSON, never raw errors."""

import errno
import json
import sys
import time
from urllib.parse import urlsplit

TAG = "@vj-gdown "


def emit(**value):
    print(TAG + json.dumps(value, ensure_ascii=True, separators=(",", ":")), flush=True)


def error_kind(error):
    import requests
    from gdown.exceptions import DownloadError, FileURLRetrievalError

    if isinstance(error, FileURLRetrievalError):
        detail = str(error).lower()
        if any(text in detail for text in ("too many users", "quota", "at this time")):
            return "quota"
        return "permission"
    if isinstance(error, requests.exceptions.HTTPError) and error.response is not None:
        status = error.response.status_code
        if status in (401, 403):
            return "permission"
        if status in (404, 410):
            return "not_found"
        if status >= 500:
            return "service"
    if isinstance(
        error,
        (
            requests.exceptions.ConnectionError,
            requests.exceptions.Timeout,
            requests.exceptions.ChunkedEncodingError,
        ),
    ):
        return "network"
    if isinstance(error, DownloadError) and str(error).startswith(
        ("Download failed after", "Download is incomplete", "Server did not honor")
    ):
        return "network"
    if isinstance(error, OSError) and error.errno == errno.ENOSPC:
        return "disk"
    return "other"


def main():
    args = sys.argv[1:]
    url = sys.stdin.readline(8193).rstrip("\n")
    parsed = urlsplit(url)
    if (
        not 1 <= len(args) <= 2
        or not 0 < len(url) <= 8192
        or parsed.scheme != "https"
        or parsed.netloc != "drive.google.com"
        or parsed.path != "/uc"
    ):
        emit(error="other")
        return 1
    mode, *destination = args
    try:
        import gdown
    except ImportError:
        emit(error="other")
        return 1

    try:
        if mode == "resolve" and not destination:
            found = gdown.download(
                url, quiet=True, use_cookies=False, skip_download=True, timeout=30
            )
            emit(name=found.path)
        elif mode == "download" and destination:
            last = 0.0

            def progress(done, total):
                nonlocal last
                now = time.monotonic()
                if now - last >= 0.25:
                    last = now
                    emit(done=done, total=total)

            result = gdown.download(
                url,
                destination[0],
                quiet=True,
                use_cookies=False,
                resume=False,
                progress=progress,
                timeout=60,
            )
            if result is None:
                emit(error="other")
                return 1
        else:
            emit(error="other")
            return 1
    except Exception as error:
        emit(error=error_kind(error))
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
