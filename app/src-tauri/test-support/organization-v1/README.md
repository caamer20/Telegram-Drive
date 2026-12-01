# Organization manifest v1 fixture

The manifest and expected graph are manually authored synthetic data. The three references deliberately include the same message number in two channels and a missing Saved Messages file. The passphrase in vector.json is public fixture input.

organization-v1.tdorg was encrypted once with the local candidate's production TDENC2 writer and retained with its SHA-256. Application E2E verifies the checksum, authenticates the saved bytes through the native reader, imports into a clean profile and compares the result with graph.json. Normal test execution reads the retained ciphertext. A new randomized writer output is checked through the same reader.

Keep these bytes and the logical expected graph for future reader compatibility. The fixture checks format and application behavior through a native process. Independent cryptographic review and installed-platform acceptance have their own release evidence.
