/** A deterministic PDF of blue pages without fonts or external data. */
export function bluePagePdf(pages = 1): string {
  const content = '0 0 1 rg\n0 0 300 200 re\nf\n';
  const refs = Array.from({ length: pages }, (_, index) => `${index + 3} 0 R`);
  const pageObject = `<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 200] /Contents ${pages + 3} 0 R /Resources << >> >>`;
  const objects = [
    '<< /Type /Catalog /Pages 2 0 R >>',
    `<< /Type /Pages /Kids [${refs.join(' ')}] /Count ${pages} >>`,
    ...refs.map(() => pageObject),
    `<< /Length ${content.length} >>\nstream\n${content}endstream`,
  ];
  let body = '%PDF-1.4\n';
  const offsets: number[] = [];
  objects.forEach((object, index) => {
    offsets.push(body.length);
    body += `${index + 1} 0 obj\n${object}\nendobj\n`;
  });
  const xref = body.length;
  body += `xref\n0 ${objects.length + 1}\n0000000000 65535 f \n`;
  for (const offset of offsets) body += `${String(offset).padStart(10, '0')} 00000 n \n`;
  body += `trailer\n<< /Size ${objects.length + 1} /Root 1 0 R >>\nstartxref\n${xref}\n%%EOF\n`;
  return Buffer.from(body, 'latin1').toString('base64');
}
