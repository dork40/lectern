"""Which HTTPS certificates to trust on Windows."""
import functools
import logging
import ssl

log = logging.getLogger(__name__)


@functools.cache
def context():
    """Windows fetches most root certificates only when a program of its own needs them, so on a new
    computer Python finds hardly any and no website could be reached. Mozilla's list comes with Lectern;
    what Windows has, say from a company, counts as well."""
    ctx = ssl.create_default_context()
    try:
        import certifi
        with open(certifi.where(), encoding="utf-8") as f:       # OpenSSL itself can't open every path
            ctx.load_verify_locations(cadata=f.read())
    except (ImportError, OSError, ssl.SSLError) as e:
        log.warning("only the certificates Windows has: %s", e)
    return ctx
