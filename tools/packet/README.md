# Dekker Binary Wire-Schema Verifier & Codegen (`dekker packet`, P8.2c / `#71`)

Zero-dependency Python 3 tool verifying zero-padding binary wire schemas and generating fail-closed Edition 2027 `.dk` codecs (`wire struct`, `Encode<Name>`, and bounds-checked `TryDecode<Name> -> <Name> ! PacketErr`).

## Quickstart
```sh
python3 tools/packet/dekker_packet.py schema.json --emit-dk src/wire_codec.dk
python3 tools/packet/dekker_packet.py schema.json --json
python3 -m unittest discover -s tools/packet -p 'test_*.py' -v
```
