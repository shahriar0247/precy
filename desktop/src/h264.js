// Normalize native Annex B frames to explicit AVC configuration + length-prefixed
// samples. Some system webviews mis-negotiate Annex B without codec_data.
export function nals(data) {
  const starts = [];
  for (let index = 0; index + 2 < data.length; index++) {
    if (data[index] !== 0 || data[index + 1] !== 0) continue;
    const prefix =
      data[index + 2] === 1
        ? 3
        : data[index + 2] === 0 && data[index + 3] === 1
          ? 4
          : 0;
    if (prefix) {
      starts.push([index, index + prefix]);
      index += prefix - 1;
    }
  }
  if (!starts.length) throw Error("Native video frame has no H.264 start code");
  if (starts.length > 4096) throw Error("Too many H.264 units in one frame");
  return starts.map(([, start], index) => {
    let end = starts[index + 1]?.[0] ?? data.length;
    while (end > start && data[end - 1] === 0) end--;
    if (end === start) throw Error("Empty H.264 unit");
    return data.subarray(start, end);
  });
}
export function avcConfig(data) {
  const units = nals(data),
    sps = units.find((unit) => (unit[0] & 31) === 7),
    pps = units.find((unit) => (unit[0] & 31) === 8);
  if (
    !sps ||
    !pps ||
    sps.length < 4 ||
    sps.length > 65535 ||
    pps.length > 65535
  )
    throw Error("The stream did not include valid H.264 parameter sets");
  return {
    codec:
      "avc1." +
      [...sps.subarray(1, 4)]
        .map((byte) => byte.toString(16).padStart(2, "0"))
        .join(""),
    description: new Uint8Array([
      1,
      sps[1],
      sps[2],
      sps[3],
      255,
      225,
      sps.length >> 8,
      sps.length & 255,
      ...sps,
      1,
      pps.length >> 8,
      pps.length & 255,
      ...pps,
    ]),
  };
}
export function avcSample(data) {
  const units = nals(data),
    size = units.reduce((size, unit) => size + 4 + unit.length, 0),
    output = new Uint8Array(size),
    view = new DataView(output.buffer);
  let offset = 0;
  for (const unit of units) {
    view.setUint32(offset, unit.length);
    output.set(unit, offset + 4);
    offset += 4 + unit.length;
  }
  return output;
}
