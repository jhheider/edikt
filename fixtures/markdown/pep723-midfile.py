#!/usr/bin/env -S uv run
"""Fetch a URL and print its status code.

This docstring documents PEP 723 metadata without opening a block:
# /// script
# requires-python = ">=3.9"
# ///
"""

# /// script
# requires-python = ">=3.11"
# dependencies = [
#   "requests",
# ]
# ///

import requests

print(requests.__version__)
