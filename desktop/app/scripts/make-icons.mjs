import fs from 'node:fs';
import zlib from 'node:zlib';

const svg = fs.readFileSync(new URL('../../../assets/icon.svg', import.meta.url), 'utf8');
const bg = svg.match(/fill="#([0-9a-f]{6})"/i)?.[1] ?? '2563eb';
const fg = 'ffffff';
const color = (hex) => [0, 2, 4].map((n) => parseInt(hex.slice(n, n + 2), 16));
const crcTable = Array.from({ length: 256 }, (_, n) => { let c=n; for(let k=0;k<8;k++) c=(c&1)?0xedb88320^(c>>>1):c>>>1; return c>>>0; });
function crc32(buf) { let c=0xffffffff; for(const b of buf) c=crcTable[(c^b)&255]^(c>>>8); return (c^0xffffffff)>>>0; }
function chunk(type, data) { const name=Buffer.from(type); const out=Buffer.alloc(12+data.length); out.writeUInt32BE(data.length,0); name.copy(out,4); data.copy(out,8); out.writeUInt32BE(crc32(Buffer.concat([name,data])),8+data.length); return out; }
function png(size) {
  const rows=[]; const scale=size/64; const b=color(bg), f=color(fg);
  const p=[0b11110,0b10001,0b10001,0b11110,0b10000,0b10000,0b10000];
  for(let y=0;y<size;y++) { const row=Buffer.alloc(1+size*4); for(let x=0;x<size;x++) {
    let fill=b; const sx=Math.floor(x/scale), sy=Math.floor(y/scale);
    const cx=sx<14?14:sx>49?49:sx, cy=sy<14?14:sy>49?49:sy;
    const inside=(sx-cx)**2+(sy-cy)**2<=14**2;
    if(sx>=19&&sx<45&&sy>=14&&sy<50) { const px=Math.floor((sx-19)/5), py=Math.floor((sy-14)/5); if(px<5&&py<7&&((p[py]>>(4-px))&1)) fill=f; }
    row.set([...fill,inside?255:0],1+x*4);
  } rows.push(row); }
  const ihdr=Buffer.alloc(13); ihdr.writeUInt32BE(size,0); ihdr.writeUInt32BE(size,4); ihdr[8]=8; ihdr[9]=6;
  return Buffer.concat([Buffer.from([137,80,78,71,13,10,26,10]),chunk('IHDR',ihdr),chunk('IDAT',zlib.deflateSync(Buffer.concat(rows))),chunk('IEND',Buffer.alloc(0))]);
}
const dir=new URL('../icons/',import.meta.url); fs.mkdirSync(dir,{recursive:true});
const icon32=png(32), icon128=png(128); fs.writeFileSync(new URL('32x32.png',dir),icon32); fs.writeFileSync(new URL('128x128.png',dir),icon128);
const header=Buffer.alloc(22); header.writeUInt16LE(0,0); header.writeUInt16LE(1,2); header.writeUInt16LE(1,4); header[6]=32; header[7]=32; header[8]=0; header[9]=0; header.writeUInt16LE(1,10); header.writeUInt16LE(32,12); header.writeUInt32LE(icon32.length,14); header.writeUInt32LE(22,18);
fs.writeFileSync(new URL('icon.ico',dir),Buffer.concat([header,icon32]));
