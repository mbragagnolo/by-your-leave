# Test keys

`device_a.der` and `device_b.der` are RSA-2048 private keys (PKCS#8, DER) made for the stage B tests (`chat_b_exit_criteria.rs`) and nothing else. They stand in for Windows Hello keys, which only a person at the machine can use.

They are not secrets. No installation has them enrolled, and a kernel trusts only the keys enrolled in its own log: the first from an elevated caller with User Account Control prompting, every later one by a signature from an enrolled device (D-67). A secret scanner that flags them can be told they are test fixtures.

`device_c.der` is one more of the same kind, made for #142's tests (`issue142_phone_enrolment.rs`): the new key a phone makes when a fingerprint takes over, enrolled under the phone's name once its old device is revoked.
