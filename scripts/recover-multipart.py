#!/usr/bin/env python3
"""Offline TDMP1 v1 validation and verified plain export assembly. Python 3.9+."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import signal
import stat
import sys
import tempfile
import unicodedata

PART_SIZE = 1_900_000_000
MAX_TOTAL = 243_200_000_000
DIGEST = re.compile(r'[0-9a-f]{64}\Z')
UUID = re.compile(r'[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}\Z')
MIME = re.compile(r"[a-z0-9!#$%&'*+.^_~|`-]+/[a-z0-9!#$%&'*+.^_~|`-]+\Z")


class RecoveryError(Exception):
    pass


def require(value, error='INVALID_RECOVERY_INPUT'):
    if not value:
        raise RecoveryError(error)


def integer(text):
    require(re.fullmatch(r'0|[1-9][0-9]*', text))
    require(len(text) <= 20)
    return int(text)


def no_float(_):
    raise RecoveryError('INVALID_INTEGER_ENCODING')


def pairs(items):
    output = {}
    for key, value in items:
        require(key not in output, 'DUPLICATE_JSON_KEY')
        output[key] = value
    return output


def identity(info):
    return (info.st_dev, info.st_ino, info.st_size, info.st_mtime_ns, info.st_ctime_ns)


def open_regular(file):
    before = os.lstat(file)
    require(stat.S_ISREG(before.st_mode), 'REGULAR_FILE_REQUIRED')
    fd = os.open(file, os.O_RDONLY | getattr(os, 'O_NOFOLLOW', 0) | getattr(os, 'O_BINARY', 0))
    try:
        require(identity(before) == identity(os.fstat(fd)), 'INPUT_REPLACED')
        return os.fdopen(fd, 'rb')
    except BaseException:
        os.close(fd)
        raise


def unchanged(file, stream, before):
    require(identity(before) == identity(os.fstat(stream.fileno())) == identity(os.lstat(file)), 'INPUT_REPLACED')


def read_json(file, limit):
    with open_regular(file) as stream:
        before = os.fstat(stream.fileno())
        require(0 < before.st_size <= limit, 'JSON_SIZE_LIMIT')
        raw = stream.read(limit + 1)
        unchanged(file, stream, before)
    if raw.startswith((b'TDENC1', b'TDENC2', b'TDVLT2', b'TDREC2')):
        raise RecoveryError('PROTECTED_RECOVERY_UNAVAILABLE')
    require(not raw.startswith(b'\xef\xbb\xbf'), 'JSON_BOM_FORBIDDEN')
    text = raw.decode('utf-8', errors='strict')
    # Reject lone surrogate escapes even if JSON parsing accepts them.
    parsed = json.loads(text, object_pairs_hook=pairs, parse_int=integer,
                        parse_float=no_float, parse_constant=no_float)
    json.dumps(parsed, ensure_ascii=False).encode('utf-8', errors='strict')
    return parsed


def keys(value, expected):
    require(type(value) is dict and set(value) == set(expected))
    require(all(item is not None for item in value.values()))


def number(value, low, high):
    require(type(value) is int and low <= value <= high)


def basename(value):
    require(type(value) is str and 0 < len(value.encode('utf-8')) <= 255)
    require(value not in ('.', '..') and not any(c in '/\\' or unicodedata.category(c) in ('Cc', 'Cf', 'Cs') for c in value))
    require(not any(c in '<>:"|?*' for c in value) and value[-1] not in ' .')
    require(not re.match(r'^(?:CON|PRN|AUX|NUL|COM[1-9]|LPT[1-9])(?:\.|$)', value, re.I))


def manifest(file, export):
    data = read_json(file, 65_536)
    keys(data, ['schema', 'file_uuid', 'original_name', 'mime_type', 'total_plaintext_size',
                'full_sha256', 'part_size', 'encrypted', 'parts'])
    require(data['schema'] == 'tdmp/v1' and type(data['file_uuid']) is str and UUID.fullmatch(data['file_uuid']))
    require(file.name == data['file_uuid'] + '.tdpart.json', 'MANIFEST_FILENAME_MISMATCH')
    basename(data['original_name'])
    require(type(data['mime_type']) is str and len(data['mime_type']) <= 255 and MIME.fullmatch(data['mime_type']))
    number(data['total_plaintext_size'], 1, MAX_TOTAL)
    number(data['part_size'], 1, PART_SIZE)
    require(type(data['full_sha256']) is str and DIGEST.fullmatch(data['full_sha256']))
    require(type(data['encrypted']) is bool)
    if data['encrypted']:
        raise RecoveryError('PROTECTED_RECOVERY_UNAVAILABLE')
    require(type(data['parts']) is list and 2 <= len(data['parts']) <= 128)
    count = (data['total_plaintext_size'] + data['part_size'] - 1) // data['part_size']
    require(count == len(data['parts']))
    keys(export, ['schema', 'manifest_message_id', 'documents'])
    require(export['schema'] == 'tdmp-export/v1')
    number(export['manifest_message_id'], 1, 2_147_483_647)
    require(type(export['documents']) is list and len(export['documents']) == count)
    ids = {export['manifest_message_id']}
    total = 0
    for index, (part, recorded) in enumerate(zip(data['parts'], export['documents'])):
        keys(part, ['index', 'message_id', 'plaintext_size', 'ciphertext_size', 'sha256'])
        number(part['index'], index, index)
        number(part['message_id'], 1, 2_147_483_647)
        require(part['message_id'] not in ids, 'DUPLICATE_MESSAGE_ID')
        ids.add(part['message_id'])
        size = data['part_size'] if index < count - 1 else data['total_plaintext_size'] - total
        number(part['plaintext_size'], size, size)
        number(part['ciphertext_size'], size, size)
        require(type(part['sha256']) is str and DIGEST.fullmatch(part['sha256']))
        keys(recorded, ['message_id', 'filename', 'caption'])
        number(recorded['message_id'], part['message_id'], part['message_id'])
        require(recorded['filename'] == data['file_uuid'] + '.part' + str(index).zfill(4) + '.tdpart', 'PART_FILENAME_MISMATCH')
        require(recorded['caption'] == 'TDMP1_PART', 'PART_MARKER_MISMATCH')
        total += size
    require(total == data['total_plaintext_size'])
    return data


def verify(data, export, directory, output):
    full = hashlib.sha256()
    total = 0
    for part, recorded in zip(data['parts'], export['documents']):
        file = directory / recorded['filename']
        with open_regular(file) as stream:
            before = os.fstat(stream.fileno())
            require(before.st_size == part['ciphertext_size'], 'PART_LENGTH_MISMATCH')
            digest = hashlib.sha256()
            size = 0
            while True:
                chunk = stream.read(1024 * 1024)
                if not chunk:
                    break
                size += len(chunk)
                require(size <= part['plaintext_size'], 'PART_LENGTH_MISMATCH')
                digest.update(chunk)
                full.update(chunk)
                if output is not None:
                    output.write(chunk)
            unchanged(file, stream, before)
        require(size == part['plaintext_size'] and digest.hexdigest() == part['sha256'], 'PART_DIGEST_MISMATCH')
        total += size
    require(total == data['total_plaintext_size'] and full.hexdigest() == data['full_sha256'], 'FILE_DIGEST_MISMATCH')


def interrupted(_signal, _frame):
    raise RecoveryError('RECOVERY_INTERRUPTED')


def main():
    parser = argparse.ArgumentParser(description='Verify exported plain TDMP1 files offline and assemble without overwriting a destination.')
    parser.add_argument('--manifest', required=True, type=Path)
    parser.add_argument('--index', required=True, type=Path)
    parser.add_argument('--parts', required=True, type=Path)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument('--inspect', action='store_true')
    mode.add_argument('--output', type=Path)
    args = parser.parse_args()
    os.umask(0o077)
    for value in [signal.SIGINT, signal.SIGTERM]:
        signal.signal(value, interrupted)
    stage = None
    try:
        export = read_json(args.index, 65_536)
        data = manifest(args.manifest, export)
        directory = args.parts.resolve(strict=True)
        require(directory.is_dir(), 'PART_DIRECTORY_REQUIRED')
        if args.inspect:
            verify(data, export, directory, None)
        else:
            target = args.output.absolute()
            basename(target.name)
            require(not os.path.lexists(target), 'DESTINATION_EXISTS')
            # mkstemp guarantees a unique private stage on the destination volume.
            fd, stage = tempfile.mkstemp(prefix='.tdmp-', dir=target.parent)
            with os.fdopen(fd, 'wb') as output:
                os.fchmod(output.fileno(), 0o600) if hasattr(os, 'fchmod') else None
                verify(data, export, directory, output)
                output.flush()
                os.fsync(output.fileno())
            # Link creation is atomic and fails when another file wins the name.
            # Unsupported filesystems fail closed. Existing files are never replaced.
            os.link(stage, target)
            os.unlink(stage)
            stage = None
        print(json.dumps(dict(schema='tdmp/v1', parts=len(data['parts']), total_plaintext_size=data['total_plaintext_size'], verified=True, encrypted=False), separators=(',', ':')))
        return 0
    except (RecoveryError, OSError, ValueError, UnicodeError, TypeError, OverflowError, RecursionError):
        error = sys.exc_info()[1]
        code = str(error) if isinstance(error, RecoveryError) else 'RECOVERY_FAILED'
        print('Recovery failed. ' + code, file=sys.stderr)
        return 1
    finally:
        if stage is not None:
            try:
                os.unlink(stage)
            except OSError:
                pass


if __name__ == '__main__':
    sys.exit(main())
