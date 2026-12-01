import { test } from "node:test";
import assert from "node:assert/strict";
import { avcConfig, avcSample, nals } from "./h264.js";
test("AVC record and samples describe the same native SPS/PPS", () => {
  const data = new Uint8Array([
    0, 0, 0, 1, 0x67, 0x64, 0, 0x34, 0x80, 0, 0, 1, 0x68, 0xee, 0x80, 0, 0, 0,
    1, 0x65, 0x88,
  ]);
  const config = avcConfig(data);
  assert.equal(config.codec, "avc1.640034");
  assert.deepEqual(
    [...config.description],
    [
      1, 100, 0, 52, 255, 225, 0, 5, 103, 100, 0, 52, 128, 1, 0, 3, 104, 238,
      128,
    ],
  );
  const sample = avcSample(data),
    view = new DataView(sample.buffer);
  let offset = 0;
  const decoded = [];
  while (offset < sample.length) {
    const length = view.getUint32(offset);
    offset += 4;
    assert.ok(length > 0 && offset + length <= sample.length);
    decoded.push(sample.slice(offset, offset + length));
    offset += length;
  }
  assert.deepEqual(decoded, nals(data));
});
test("invalid native frames cannot configure a decoder", () => {
  assert.throws(() => avcConfig(new Uint8Array([0, 0, 1, 0x65, 0x88])));
  assert.throws(() => avcSample(new Uint8Array([1, 2, 3])));
  assert.throws(() => avcSample(new Uint8Array([0, 0, 1, 0, 0, 1])));
});
