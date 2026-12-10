"""Validate the immutable Stereo revision used by stand source and profile setup."""

import os
import re

DEFAULT_STEREO_REVISION = '6a64c37cbb2b25b273d6e7f6f35c708a838c4f02'


def stereo_revision(value: str | None = None) -> str:
    revision = value if value is not None else os.environ.get('STAND_STEREO_REVISION', DEFAULT_STEREO_REVISION)
    if not re.fullmatch(r'[0-9a-f]{40}', revision):
        raise ValueError('STAND_STEREO_REVISION must be a full lowercase Git SHA')
    return revision
