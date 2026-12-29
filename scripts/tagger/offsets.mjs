// Writes src-tauri/src/addons/tags/offsets.rs: where in model.onnx each tensor
// of the model lies. The app fetches that one file and checks its SHA-256, so
// the places can be compiled in, and it needs no reader of ONNX files.
//
// Usage: node scripts/tagger/offsets.mjs <model.onnx>
// The file is model.onnx of SmilingWolf/wd-vit-tagger-v3 on Hugging Face.
import { createHash } from 'node:crypto';
import { readFileSync, writeFileSync } from 'node:fs';

const SHA256 = '35f23693620b668f4d53fd3c62bf65e40af739bc52c7eb0fbc49258b58d065b6';
const OUT = new URL('../../src-tauri/src/addons/tags/offsets.rs', import.meta.url);
const [BLOCKS, TOKENS, WIDTH, HIDDEN, OUTPUTS] = [12, 784, 768, 3072, 10861];

const path = process.argv[2];
if (!path) throw new Error('usage: node scripts/tagger/offsets.mjs <model.onnx>');
const file = readFileSync(path);
if (createHash('sha256').update(file).digest('hex') !== SHA256)
  throw new Error('this is not the model the app knows');

// Just enough of the protocol buffers an ONNX file is written in.
function varint(at) {
  let value = 0;
  let shift = 1;
  let byte;
  do {
    byte = file[at++];
    value += (byte & 127) * shift;
    shift *= 128;
  } while (byte & 128);
  return [value, at];
}

/** The fields of a message: [number, value] or [number, start, end]. */
function* fields(start, end) {
  let at = start;
  while (at < end) {
    let key, value;
    [key, at] = varint(at);
    const [number, kind] = [Math.floor(key / 8), key & 7];
    if (kind === 0) {
      [value, at] = varint(at);
      yield [number, value];
    } else if (kind === 2) {
      [value, at] = varint(at);
      yield [number, at, at + value];
      at += value;
    } else at += kind === 5 ? 4 : 8;
  }
}

const text = (start, end) => file.toString('utf8', start, end);

const tensors = new Map();
const weights = new Map();
for (const [n, a, b] of fields(0, file.length)) {
  if (n !== 7) continue; // the graph
  for (const [kind, from, to] of fields(a, b)) {
    if (kind === 5) {
      // A tensor: dims, type, name, raw data.
      const tensor = { dims: [] };
      for (const [f, x, y] of fields(from, to)) {
        if (f === 1 && y === undefined) tensor.dims.push(x);
        if (f === 1 && y !== undefined)
          for (let at = x, v; at < y;) {
            [v, at] = varint(at);
            tensor.dims.push(v);
          }
        if (f === 2) tensor.type = x;
        if (f === 8) tensor.name = text(x, y);
        if (f === 9) Object.assign(tensor, { at: x, bytes: y - x });
      }
      tensors.set(tensor.name, tensor);
    } else if (kind === 1) {
      // A node: what a MatMul multiplies by, under the name of what it gives.
      const inputs = [];
      let output, op;
      for (const [f, x, y] of fields(from, to)) {
        if (f === 1) inputs.push(text(x, y));
        if (f === 2) output ??= text(x, y);
        if (f === 4) op = text(x, y);
      }
      if (op === 'MatMul') weights.set(output, inputs[1]);
    }
  }
}

const places = [];
function take(name, ...dims) {
  const tensor = tensors.get(name);
  if (!tensor || tensor.type !== 1 || String(tensor.dims) !== String(dims))
    throw new Error(`${name}: ${tensor?.dims} and not ${dims}`);
  const count = dims.reduce((a, b) => a * b);
  if (tensor.bytes !== count * 4) throw new Error(`${name}: ${tensor.bytes} bytes`);
  places.push([tensor.at, count]);
}
const layer = (name, width) => {
  take(`${name}.weight`, width);
  take(`${name}.bias`, width);
};

take('core_model.patch_embed.proj.weight', WIDTH, 3, 16, 16);
take('core_model.patch_embed.proj.bias', WIDTH);
take('core_model.pos_embed', 1, TOKENS, WIDTH);
for (let i = 0; i < BLOCKS; i++) {
  const block = `core_model.blocks.${i}`;
  const linear = (part, from, to) => {
    const node = `/core_model/blocks/blocks.${i}/${part.replace('.', '/')}/MatMul_output_0`;
    take(weights.get(node), from, to);
    take(`${block}.${part}.bias`, to);
  };
  layer(`${block}.norm1`, WIDTH);
  linear('attn.qkv', WIDTH, 3 * WIDTH);
  linear('attn.proj', WIDTH, WIDTH);
  layer(`${block}.norm2`, WIDTH);
  linear('mlp.fc1', WIDTH, HIDDEN);
  linear('mlp.fc2', HIDDEN, WIDTH);
}
layer('core_model.norm', WIDTH);
take('core_model.head.weight', OUTPUTS, WIDTH);
take('core_model.head.bias', OUTPUTS);

writeFileSync(
  OUT,
  `//! Written by scripts/tagger/offsets.mjs from model.onnx. Where each tensor of
//! the calculation lies in the file, in the order it is used: (byte, numbers).

/// The bytes of the whole file.
pub(super) const LENGTH: u64 = ${file.length};

#[rustfmt::skip]
pub(super) static TENSORS: [(u64, usize); ${places.length}] = [
${places.map(([at, count]) => `    (${at}, ${count}),`).join('\n')}
];
`,
);
console.log(`${places.length} tensors`);
