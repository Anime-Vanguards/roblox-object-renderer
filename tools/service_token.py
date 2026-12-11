"""The headers a request to r-object's render service needs (docs/service.md, "HTTP API").

`X-R-Object: 1`, and `X-R-Object-Token`: the hex HMAC-SHA256 of "<port>/<nonce>" (the service's record) keyed with this
account's token (<state dir>/services/service.token). A record without a nonce is a service's from before tokens,
which needs no proof."""
import hashlib
import hmac
from pathlib import Path


def headers(state, info):
	"""The headers for a request to the service `info` (its record in the state dir `state`)."""
	headers = {"X-R-Object": "1"}
	nonce = info.get("nonce")
	if nonce:
		token = (Path(state) / "services" / "service.token").read_text().strip()
		headers["X-R-Object-Token"] = hmac.new(token.encode(), f"{info['port']}/{nonce}".encode(), hashlib.sha256).hexdigest()
	return headers
