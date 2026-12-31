# Test archives

Small archives for the tests of unpacking (`src/jobs/extract`). They are
test data only and are not part of the app.

## Made for this project

Written by WinRAR 7.13 (`.rar`, `span.z01` + `span.zip`) and 7-Zip 26.01
(`.7z`, `split.zip.001`...). Unless said otherwise each holds `hello.txt`
(`hello from an archive`), `dir/表紙.txt` (`inside a folder`) and `noise.bin`
(5,000 random bytes). The password is `secret` where there is one.

| File                                           | What it is                                                           |
| ---------------------------------------------- | -------------------------------------------------------------------- |
| `plain.rar`, `plain.7z`                        | nothing special                                                      |
| `solid.rar`                                    | solid                                                                |
| `enc.rar`, `enc.7z`                            | the files are locked                                                 |
| `names.rar`, `names.7z`                        | the names are locked, too                                            |
| `split.part1.rar`...                           | in 2 KB parts                                                        |
| `locksplit.part1.rar`...                       | in parts, names locked                                               |
| `solidsplit.part1.rar`...                      | solid, locked, BLAKE2 checksums, in parts                            |
| `split.7z.001`..., `split.zip.001`...          | split by bytes                                                       |
| `span.z01`, `span.zip`                         | a ZIP split as PKZIP does it                                         |
| `ppmd.7z`, `bzip2.7z`, `deflate.7z`, `bcj2.7z` | other methods                                                        |
| `hostile.7z`, `hostile.rar`                    | names that try to leave the folder, or that Windows keeps for itself |
| `copies.rar`                                   | a file, a copy of it kept as a reference, and a hard link to it      |
| `edge.part1.rar`, `.part2.rar`                 | names locked, in parts, `a.bin` ending exactly where part 1 does     |
| `anti.7z`                                      | one item that only says to delete (written by hand, not by 7-Zip)    |

## `old/`: from the test suite of `rars`

Copied unchanged from <https://github.com/bitplane/rars> (`tests/fixtures`),
under its licences: Apache-2.0, except `symlink.rar`, which is libarchive's
(BSD 2-Clause).

| File                                     | What it is                                             | Password   |
| ---------------------------------------- | ------------------------------------------------------ | ---------- |
| `multivol_oldnaming_rar300.rar` + `.r00` | RAR 3 parts named the old way; 64 KB `bigtext_64k.bin` |            |
| `rar4_header_encrypted.rar`              | RAR 3, names locked                                    | `password` |
| `rar4_unicode_name_encrypted.rar`        | RAR 3, a locked file with a Chinese name               | `test`     |
| `readme_154_password.rar`                | RAR 1.5, locked                                        | `password` |
| `SOLID.RAR`                              | RAR 2.5, solid                                         |            |
| `stored_rar70.rar`                       | RAR 7                                                  |            |
| `algorithm_version_2.rar`                | a compression no reader knows yet                      |            |
| `symlink.rar`                            | RAR 5 with links                                       |            |
