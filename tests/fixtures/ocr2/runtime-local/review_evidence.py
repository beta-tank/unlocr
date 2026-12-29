#!/usr/bin/env python3
"""Audit exact captures and summarize semantic failures without promoting a backend."""

import argparse
import base64
import hashlib
import importlib.util
import json
from pathlib import Path
import sys


BASE = Path(__file__).resolve().parent
ROOT = BASE.parents[3]


def load(path):
    return json.loads(path.read_bytes())


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--replay-dir', type=Path,
                        help='Audit a fresh parser replay without replacing the original historical review.json')
    args = parser.parse_args()
    case = BASE / 'cpu-base273'
    probe = case / 'probe'
    spec = importlib.util.spec_from_file_location('probe', ROOT / 'scripts/ocr2_probe.py')
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    exchanges = []
    for path in sorted(probe.glob('*/transport.json')):
        meta = load(path)
        raw = (path.parent / 'response.body').read_bytes()
        assert hashlib.sha256(raw).hexdigest() == meta['response_sha256'], path
        assert len(raw) == meta['response_bytes'], path
        request = path.parent / 'request.json'
        if request.exists():
            data = request.read_bytes()
            assert hashlib.sha256(data).hexdigest() == meta['request_sha256'], path
            assert len(data) == meta['request_bytes'], path
        exchanges.append(dict(case=path.parent.name, http_status=meta['http_status'],
                              request_bytes=meta['request_bytes'], response_bytes=len(raw)))
    nonstream = load(probe / 'document-nonstream/response.body')
    text = nonstream['choices'][0]['message']['content']
    completion = module.Completion()
    # Feed actual SSE byte-by-byte, independently of original network chunking.
    for byte in (probe / 'document-stream/response.body').read_bytes():
        completion.feed(bytes([byte]))
    completion.end()
    assert completion.summary(3, True)['transport_and_page_count_ok']
    assert completion.text == text
    manifest = load(probe / 'manifest.json')
    segments = text.split('<PAGE>')[1:]
    for segment, page in zip(segments, manifest['pages'], strict=True):
        for line in page['lines']:
            assert line in segment, line
        for row in page['table']:
            for cell in row:
                assert f'<td>{cell}</td>' in segment, cell
    for name in ['document-nonstream', 'document-stream',
                 'context-overflow-nonstream', 'context-overflow-stream']:
        request = load(probe / name / 'request.json')
        content = request['messages'][0]['content']
        assert len(content) == 4
        assert request['messages'][0]['role'] == 'user' and len(request['messages']) == 1
        assert request['preserved_tokens'] == ['<PAGE>', '<BLOCK>', '<FORK>']
        for index, page in enumerate(manifest['pages']):
            data = base64.b64decode(content[index]['image_url']['url'].split(',')[1])
            assert hashlib.sha256(data).hexdigest() == page['sha256']
        if name.startswith('document'):
            assert content[-1] == {'type': 'text', 'text': 'Multi page parsing.'}
            assert request['max_tokens'] == 2048
        else:
            error = load(probe / name / 'response.body')['error']
            assert error['type'] == 'exceed_context_size_error'
            assert error['n_prompt_tokens'] == 40828 and error['n_ctx'] == 32768
    assert load(probe / 'run.json')['template_observations']['exact_prefix_then_instruction']
    replay = args.replay_dir or case / 'primary-parser-replay'
    layout = load(replay / 'page_01-document.document/layout.json')
    saved = (replay / 'page_01-document.document/requests/window-0000.raw.txt').read_bytes()
    assert saved == text.encode(), 'Rust application must have parsed the exact model output bytes'
    assert len(layout['pages']) == 3
    pages = []
    block_pages = {block['id']: page['number'] for page in layout['pages'] for block in page['blocks']}
    cross_page_edges = []
    for page in layout['pages']:
        for block in page['blocks']:
            predecessor = block['continuationOf']
            if predecessor is not None and block_pages[predecessor] != page['number']:
                cross_page_edges.append([block['id'], predecessor])
        pages.append(dict(number=page['number'], block_kinds=[b['kind'] for b in page['blocks']],
                          continuation_edges=[{'block': b['id'], 'predecessor': b['continuationOf']}
                                              for b in page['blocks'] if b['continuationOf'] is not None]))
    marker_tokens = {marker: load(probe / f'tokenize-marker-{index}/response.body')['tokens']
                     for index, marker in enumerate(module.MARKERS)}
    supervisor = load(case / 'supervisor.json')
    result = dict(
        evidence_kind='review-of-real-inference-plus-primary-Rust-parser-replay',
        exact_transport_hashes_valid=True, exchanges=exchanges,
        stream_nonstream_assembled_equal=True,
        output_sha256=hashlib.sha256(text.encode()).hexdigest(),
        source_text_and_tables_observed_in_order=True,
        page_markers=text.count('<PAGE>'), marker_tokenization=marker_tokens,
        primary_parser_pages=pages, primary_parser_diagnostics=layout['diagnostics'],
        blank_page_primary_parser_empty=not layout['pages'][2]['blocks'],
        cross_page_continuation_edges_observed=bool(cross_page_edges),
        context_overflow='both HTTP 400; 40828 input tokens > 32768; no completion',
        native_engine_launch='failed: GLIBC_2.43 missing on host glibc 2.41',
        actual_runtime='unmodified pinned engine via isolated Ubuntu glibc 2.43 loader',
        peak_rss_kib=supervisor['peak_rss_kib'], peak_hwm_kib=supervisor['peak_hwm_kib'],
        peak_hwm_gib=supervisor['peak_hwm_kib'] / (1024 * 1024),
        sampled_swap_kib=supervisor['peak_swap_kib'],
        server_reaped=supervisor['server_reaped'],
        full_stage0_acceptance=False,
        blockers=['native ABI incompatibility',
                  *(['EOS is retained as content on the blank page'] if layout['pages'][2]['blocks'] else []),
                  'no cross-page paragraph/table links on this fixture',
                  'LEVEL markers not generated by this fixture',
                  'official SGLang/Transformers comparison unavailable'])
    if args.replay_dir is None:
        (case / 'review.json').write_text(json.dumps(result, indent=2, ensure_ascii=False) + '\n')
    print(json.dumps({k: v for k, v in result.items() if k not in ('marker_tokenization', 'exchanges')}))


if __name__ == '__main__':
    sys.dont_write_bytecode = True
    main()
