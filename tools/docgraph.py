"""Frozen documentation source graph; never executes source or reads a checkout.

capture_doc_sources(files, inventory, provider, origins=None) returns a new file
map and a deterministic provenance graph. provider(path, sha256) must return
bytes from the operator's frozen store, not an inferred current checkout.
Inventory is the exact compiler_sources array already bound by run evidence.
Use read_frozen_file(cas_root, sha256) in a CAS provider; the helper authenticates
its bytes before creating a page. Existing source_identity and example reports
must remain unchanged when a historical bundle is derived. Recompute only the
new bundle's curated file hashes and manifest hash; retain original run evidence.
"""
import hashlib
import os
import posixpath
import re
import stat

FILE_LIMIT = 4 * 1024 * 1024
TOTAL_LIMIT = 20 * 1024 * 1024
COUNT_LIMIT = 4096
LINK_LIMIT = 16384
INVENTORY_LIMIT = 1024 * 1024
_LINK = re.compile(r'\[([^\]\n]+)\]\(([^)\n]+)\)|`[^`\n]+`')
_SHA = re.compile(r'[a-f0-9]{64}')


def _path(path):
    if not isinstance(path, str) or not path or len(path) > 240:
        raise ValueError('invalid snapshot source path')
    try:
        raw = path.encode('utf8', 'strict')
    except UnicodeError as error:
        raise ValueError('snapshot source path requires Unicode scalars') from error
    if len(raw) > 240 or re.search(r'[\\\x00-\x20\x7f?#%\[\]()`<>]', path):
        raise ValueError('unsafe snapshot source path')
    if any(part in ('', '.', '..') or part.startswith('.') for part in path.split('/')):
        raise ValueError('snapshot source path requires visible relative components')
    return path


def _stamp(info):
    return (info.st_dev, info.st_ino, info.st_mode, info.st_size,
            info.st_mtime_ns, info.st_ctime_ns)


def read_frozen_file(root, relative, *, max_bytes=FILE_LIMIT):
    """Read a bounded regular file, refusing symlinks in every path component.

    This works for both a compiler-relative path and a digest-named CAS object.
    Hash authentication belongs to capture_doc_sources, not this storage adapter.
    """
    _path(relative)
    if not isinstance(max_bytes, int) or not 0 <= max_bytes <= FILE_LIMIT:
        raise ValueError('invalid snapshot read budget')
    root = os.path.abspath(os.fspath(root))
    directories = [part for part in root.split('/') if part] + relative.split('/')[:-1]
    directory_flags = os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW
    anchor = os.open('/', directory_flags)
    anchors = [anchor]
    directory_identities = []
    try:
        for component in directories:
            before = os.stat(component, dir_fd=anchor, follow_symlinks=False)
            if not stat.S_ISDIR(before.st_mode):
                raise ValueError('snapshot directory symlink or non-directory forbidden')
            child = os.open(component, directory_flags, dir_fd=anchor)
            anchors.append(child)
            if _stamp(os.fstat(child)) != _stamp(before):
                raise ValueError('snapshot directory changed during open')
            directory_identities.append((anchor, component, _stamp(before)[:3]))
            anchor = child
        name = relative.split('/')[-1]
        original = os.stat(name, dir_fd=anchor, follow_symlinks=False)
        if not stat.S_ISREG(original.st_mode) or original.st_size > max_bytes:
            raise ValueError('snapshot requires a bounded regular file; symlinks forbidden')
        fd = os.open(name, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK, dir_fd=anchor)
        try:
            before = os.fstat(fd)
            if _stamp(before) != _stamp(original):
                raise ValueError('snapshot changed during open')
            chunks = []
            remaining = before.st_size
            while remaining:
                chunk = os.read(fd, min(65536, remaining))
                if not chunk:
                    raise ValueError('snapshot changed during bounded read')
                chunks.append(chunk)
                remaining -= len(chunk)
            if (os.read(fd, 1) or _stamp(os.fstat(fd)) != _stamp(before)
                    or _stamp(os.stat(name, dir_fd=anchor, follow_symlinks=False)) != _stamp(before)):
                raise ValueError('snapshot changed during bounded read')
            for parent, component, identity in directory_identities:
                if _stamp(os.stat(component, dir_fd=parent, follow_symlinks=False))[:3] != identity:
                    raise ValueError('snapshot directory changed during bounded read')
            return b''.join(chunks)
        finally:
            os.close(fd)
    finally:
        for fd in reversed(anchors):
            os.close(fd)


def _inventory(rows):
    if not isinstance(rows, list) or not 0 < len(rows) <= COUNT_LIMIT:
        raise ValueError('snapshot inventory count budget exceeded')
    result = {}
    total = 0
    for row in rows:
        if (not isinstance(row, dict) or set(row) != {'path', 'sha256'}
                or not isinstance(row['sha256'], str) or not _SHA.fullmatch(row['sha256'])):
            raise ValueError('invalid snapshot inventory row')
        path = _path(row['path'])
        if not path.startswith('khan/') or path in result:
            raise ValueError('snapshot inventory requires unique compiler-relative paths')
        total += len(path.encode('utf8')) + 100
        if total > INVENTORY_LIMIT:
            raise ValueError('snapshot inventory byte budget exceeded')
        result[path] = row['sha256']
    return result


def _curated_files(files):
    if not isinstance(files, dict) or not files or len(files) > COUNT_LIMIT:
        raise ValueError('curated file count budget exceeded')
    result = {}
    total = 0
    for path, raw in files.items():
        _path(path)
        if not isinstance(raw, bytes) or len(raw) > FILE_LIMIT:
            raise ValueError('curated input requires bounded bytes')
        total += len(raw)
        if total > TOTAL_LIMIT:
            raise ValueError('curated byte budget exceeded')
        result[path] = raw
    return result, total


def _document_origins(files, origins):
    origins = dict(origins or {})
    for path, origin in origins.items():
        if path not in files or not path.endswith('.md'):
            raise ValueError('origin does not name a curated Markdown document')
        _path(origin)
        if not (origin.startswith('khan/docs/spec/') or origin.startswith('khan/web/')):
            raise ValueError('unsupported documentation source origin')
    return origins


def _resolve_reference(document, origin, href, files):
    """Return either a supplied destination or a compiler-relative source."""
    if re.search(r'[\\\s\x00-\x1f\x7f%?]', href) or href.startswith('/') or re.match(r'[A-Za-z][A-Za-z0-9+.-]*:', href):
        raise ValueError('unsafe documentation source reference')
    target, separator, fragment = href.partition('#')
    if not target or '#' in fragment:
        raise ValueError('malformed documentation source reference')
    current = posixpath.normpath(posixpath.join(posixpath.dirname(document), target))
    if current in files and current.endswith(('.md', '.kh')):
        return None, href, separator, fragment
    source = posixpath.normpath(posixpath.join(posixpath.dirname(origin), target))
    # Original documentation links may still need the producer's flattening.
    rebased = None
    if source.startswith('khan/docs/spec/'):
        rebased = source[len('khan/docs/spec/'):]
    elif source.startswith(('khan/examples/', 'khan/web/')):
        rebased = source[len('khan/'):]
    if rebased in files and rebased.endswith(('.md', '.kh')):
        destination = posixpath.relpath(rebased, posixpath.dirname(document) or '.')
        return None, destination + (separator + fragment if separator else ''), separator, fragment
    return source, None, separator, fragment


def _authenticated_source_text(raw, source, sha):
    if hashlib.sha256(raw).hexdigest() != sha:
        raise ValueError('frozen source SHA-256 mismatch: ' + source)
    try:
        text = raw.decode('utf8', 'strict')
    except UnicodeError as error:
        raise ValueError('frozen source requires valid UTF-8: ' + source) from error
    if re.search(r'[\x00-\x08\x0b\x0c\x0e-\x1f\x7f]', text):
        raise ValueError('frozen source contains non-text control bytes')
    return text


def _rewrite_markdown(raw, rewrite):
    try:
        text = raw.decode('utf8', 'strict')
    except UnicodeError as error:
        raise ValueError('curated Markdown requires valid UTF-8') from error
    lines = []
    fenced = False
    for line in text.splitlines(keepends=True):
        if line.startswith('```'):
            fenced = not fenced
            lines.append(line)
        elif fenced:
            lines.append(line)
        else:
            lines.append(_LINK.sub(rewrite, line))
    return ''.join(lines).encode('utf8')


def capture_doc_sources(files, inventory, provider, *, origins=None):
    """Append only authenticated, listed text source pages and rebase their links.

    Curated Markdown/Kh references already present stay byte-for-byte unchanged.
    Missing references remain unchanged for the consumer's unavailable notice,
    and graph.references explicitly records why no source was captured. Source
    fragments are dropped: these code pages provide no source-line anchors.
    origins maps curated Markdown paths to khan/docs/spec/* or khan/web/*;
    flattened spec documents and web/README*.md have those default origins.
    """
    expected = _inventory(inventory)
    result, total = _curated_files(files)
    origins = _document_origins(files, origins)
    references = []
    snapshots = {}
    loaded = {}
    source_total = 0
    link_count = 0

    def capture_source(source):
        nonlocal total, source_total
        sha = expected[source]
        if source in loaded:
            return snapshots[sha]['path'], sha
        raw = provider(source, sha)
        if not isinstance(raw, bytes) or len(raw) > FILE_LIMIT:
            raise ValueError('source provider requires bounded bytes')
        source_total += len(raw)
        if source_total > TOTAL_LIMIT:
            raise ValueError('snapshot source byte budget exceeded')
        text = _authenticated_source_text(raw, source, sha)
        loaded[source] = sha
        page = 'source-snapshots/' + sha + '.md'
        if sha not in snapshots:
            # The consumer recognizes any column-zero triple-backtick line.
            # Indent every source line, including apparent closing fences.
            content = ('# Frozen compiler source ' + sha[:12] + '\n\n'
                       'This is an authenticated source snapshot, not an executed test report.\n'
                       'No compiler, test, or dependency was executed to create this page.\n\n'
                       'Original source SHA-256: ' + sha + '\n\n'
                       '```text\n' + ''.join('  ' + line + '\n' for line in text.split('\n')) + '```\n').encode('utf8')
            if page in files:
                raise ValueError('source snapshot output collides with curated input')
            if len(content) > FILE_LIMIT or total + len(content) > TOTAL_LIMIT or len(result) >= COUNT_LIMIT:
                raise ValueError('snapshot output byte or count budget exceeded')
            total += len(content)
            result[page] = content
            snapshots[sha] = {'path': page, 'sha256': hashlib.sha256(content).hexdigest(),
                              'source_sha256': sha, 'source_paths': []}
        snapshots[sha]['source_paths'].append(source)
        return page, sha

    def rewrite(document, origin, match):
        nonlocal link_count
        if match.group(1) is None:
            return match.group(0)
        link_count += 1
        if link_count > LINK_LIMIT:
            raise ValueError('documentation reference budget exceeded')
        href = match.group(2)
        if href.startswith('https://') or href.startswith('#'):
            return match.group(0)
        source, destination, separator, fragment = _resolve_reference(document, origin, href, files)
        if destination is not None:
            return '[' + match.group(1) + '](' + destination + ')'
        reference = {'document': document, 'target': href, 'source_path': source,
                     'status': 'not_captured', 'reason': 'outside_compiler_inventory'}
        if not source.startswith('khan/'):
            reference['reason'] = 'outside_compiler_root'
            references.append(reference)
            return match.group(0)
        _path(source)
        if source not in expected:
            references.append(reference)
            return match.group(0)
        page, sha = capture_source(source)
        reference.update(status='captured', reason='authenticated_inventory_text',
                         source_sha256=sha, snapshot_path=page)
        if separator:
            reference['omitted_fragment'] = fragment
        references.append(reference)
        destination = posixpath.relpath(page, posixpath.dirname(document) or '.')
        return '[' + match.group(1) + '](' + destination + ')'

    for document in sorted(files):
        if not document.endswith('.md'):
            continue
        origin = origins.get(document)
        if origin is None:
            if document.startswith('web/README'):
                origin = 'khan/' + document
            elif '/' not in document:
                origin = 'khan/docs/spec/' + document
            else:
                continue
        encoded = _rewrite_markdown(files[document], lambda match: rewrite(document, origin, match))
        total += len(encoded) - len(files[document])
        if len(encoded) > FILE_LIMIT or total > TOTAL_LIMIT:
            raise ValueError('rewritten documentation byte budget exceeded')
        result[document] = encoded
    pages = []
    for _, item in sorted(snapshots.items()):
        paths = sorted(item['source_paths'])
        page = item['path']
        provenance = 'Original source paths in the frozen inventory:\n' + ''.join('- `' + path + '`\n' for path in paths) + '\n'
        content = result[page].replace(b'```text\n', provenance.encode('utf8') + b'```text\n', 1)
        total += len(content) - len(result[page])
        if len(content) > FILE_LIMIT or total > TOTAL_LIMIT:
            raise ValueError('snapshot provenance byte budget exceeded')
        result[page] = content
        pages.append(dict(item, source_paths=paths, sha256=hashlib.sha256(content).hexdigest()))
    graph = {'kind': 'khan-frozen-doc-source-graph', 'schema_version': 1,
             'snapshots': pages, 'references': references}
    return result, graph
