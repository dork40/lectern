#!/bin/sh
# The Python version's own tests for moved, missing and unmounted books, run against the Rust scanner.
cd "$(dirname "$0")/../.." || exit 1
export LECTERN_TOOL="${LECTERN_TOOL:-$PWD/target/debug/lectern-tool}" PYTHONPATH="tests/rust:tests:."
exec python3 -m pytest -q -p rust_scanner tests/test_moved_books.py tests/test_open_moved_book.py \
    tests/test_library_folders.py tests/test_unmounted_subfolder.py tests/test_opened_from_a_stick.py \
    tests/test_missing_books.py tests/test_chapters_file_rescan.py tests/test_cover_beside_known_book.py \
    tests/test_overwritten_book.py tests/test_another_book_in_its_place.py "$@"
