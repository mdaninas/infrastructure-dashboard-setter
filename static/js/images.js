// The model gets all photos again with every message, so they are reduced before they are stored.
const SIDE = 1600;
const KEEP = 700 * 1024;
// Below the server limit of 32 MB, with room for the rest of the request.
const LIMIT = 30 * 1024 ** 2;

// Size that fits within the side limit without enlarging small pictures.
export function fitSize(width, height, side = SIDE) {
  const scale = Math.min(1, side / Math.max(width, height));
  return [Math.max(1, Math.round(width * scale)), Math.max(1, Math.round(height * scale))];
}

function readUrl(blob) {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(reader.result);
    reader.onerror = () => reject(new Error('Gagal membaca gambar.'));
    reader.readAsDataURL(blob);
  });
}

export async function imageData(blob) {
  let bitmap;
  try {
    bitmap = await createImageBitmap(blob);
  } catch {
    throw new Error('Gambar ini rusak atau formatnya tidak didukung browser.');
  }
  const [width, height] = fitSize(bitmap.width, bitmap.height);
  const small = width === bitmap.width && height === bitmap.height;
  try {
    if (small && blob.size <= KEEP) return await readUrl(blob);
    const canvas = document.createElement('canvas');
    canvas.width = width;
    canvas.height = height;
    const pen = canvas.getContext('2d');
    // JPEG has no transparency.
    pen.fillStyle = '#fff';
    pen.fillRect(0, 0, width, height);
    pen.imageSmoothingQuality = 'high';
    pen.drawImage(bitmap, 0, 0, width, height);
    const reduced = canvas.toDataURL('image/jpeg', 0.85);
    return small && reduced.length >= (blob.size * 4) / 3 ? await readUrl(blob) : reduced;
  } finally {
    bitmap.close();
  }
}

const imagesOf = (message) =>
  (Array.isArray(message.content) ? message.content : []).filter((part) => part.type === 'image_url');

// Chats from older releases hold photos in their original size. Reduce those too.
// Returns how many messages at the start did not change.
export async function fitMessages(messages, reduce = imageData) {
  let same = messages.length;
  for (const [i, message] of messages.entries()) {
    for (const { image_url: image } of imagesOf(message)) {
      const [, type, data] = /^data:(image\/[a-z]+);base64,(.+)$/s.exec(image.url) || [];
      if (!data || data.length <= (KEEP * 4) / 3) continue;
      const bytes = Uint8Array.from(atob(data), (c) => c.charCodeAt(0));
      // A picture that cannot be read stays as it is.
      const url = await reduce(new Blob([bytes], { type })).catch(() => image.url);
      if (url !== image.url) same = Math.min(same, i);
      image.url = url;
    }
  }
  const size = messages.reduce((n, m) => n + JSON.stringify(m).length, 0);
  if (size > LIMIT) throw new Error('Percakapan ini sudah terlalu besar untuk dikirim. Mulai chat baru untuk melanjutkan.');
  return same;
}
