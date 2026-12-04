import { describe, expect, it } from 'vitest'
import { base64Size, convertBody, downloadName, extensionOf, headBytes, hexDump, previewKind } from './binary'
import { parseCurl, toCurl } from './curl'
import { defaultRequestSpec, normalizeBody } from './types'

const b64 = (bytes: number[]) => btoa(String.fromCharCode(...bytes))

describe('convertBody', () => {
  it('moves a file between the binary mode and a multipart field', () => {
    const bin = { mode: 'binary' as const, fileName: 'a.png', fileBase64: 'AAE=', contentType: 'image/png' }
    expect(convertBody(bin, 'multipart')).toEqual({
      mode: 'multipart',
      fields: [{ name: 'file', value: '', enabled: true, type: 'file', fileName: 'a.png', fileBase64: 'AAE=', contentType: 'image/png' }],
    })
    const mp = convertBody(bin, 'multipart')
    expect(convertBody(mp, 'binary')).toEqual(bin)
    expect(convertBody({ mode: 'json', content: '{}' }, 'binary')).toEqual({ mode: 'binary' })
    expect(convertBody(bin, 'json')).toEqual({ mode: 'json', content: '' })
  })

  it('keeps text fields and drops files for a urlencoded form', () => {
    const mp = convertBody({ mode: 'form', fields: [{ name: 'a', value: '1', enabled: true }] }, 'multipart')
    expect(mp).toEqual({ mode: 'multipart', fields: [{ name: 'a', value: '1', enabled: true, type: 'text' }] })
    if (mp.mode !== 'multipart') throw new Error()
    mp.fields.push({ name: 'f', value: '', enabled: true, type: 'file', fileName: 'x' })
    expect(convertBody(mp, 'form')).toEqual({ mode: 'form', fields: [{ name: 'a', value: '1', enabled: true }] })
  })

  it('normalizes a binary body', () => {
    expect(normalizeBody({ mode: 'binary', fileName: 'a', fileBase64: '', contentType: 'x/y', other: 1 })).toEqual({ mode: 'binary', fileName: 'a', contentType: 'x/y' })
  })
})

describe('response previews', () => {
  it('picks the preview by type', () => {
    expect(previewKind({ bodyBase64: 'AA==', contentType: 'image/png' })).toBe('image')
    expect(previewKind({ bodyBase64: 'AA==', contentType: 'application/pdf' })).toBe('pdf')
    expect(previewKind({ bodyBase64: 'AA==', contentType: 'audio/mpeg' })).toBe('audio')
    expect(previewKind({ bodyBase64: 'AA==', contentType: 'video/mp4; codecs=x' })).toBe('video')
    expect(previewKind({ bodyBase64: 'AA==', contentType: 'application/zip' })).toBe('binary')
    expect(previewKind({ binary: true, contentType: 'image/png' })).toBe('binary')
    expect(previewKind({ contentType: 'text/html; charset=utf-8' })).toBe('html')
    expect(previewKind({ contentType: 'image/svg+xml' })).toBe('image')
    expect(previewKind({ contentType: 'application/json' })).toBe('text')
  })

  it('names downloads', () => {
    expect(downloadName({ fileName: 'r/a:b.zip', contentType: 'application/zip' })).toBe('r_a_b.zip')
    expect(downloadName({ contentType: 'application/zip', bodyBase64: '' })).toBe('response.zip')
    expect(downloadName({ contentType: 'application/vnd.openxmlformats-officedocument.wordprocessingml.document', bodyBase64: '' })).toBe('response.docx')
    expect(downloadName({ contentType: 'application/x-unknown', bodyBase64: '' })).toBe('response.bin')
    expect(extensionOf('application/problem+json')).toBe('json')
    expect(extensionOf('text/csv; charset=utf-8')).toBe('csv')
    expect(extensionOf('application/gzip', true)).toBe('gz')
    expect(extensionOf(undefined)).toBe('txt')
  })

  it('dumps the first bytes in hex', () => {
    const bytes = headBytes(b64([0x50, 0x4b, 3, 4, ...'hello world!!'.split('').map((c) => c.charCodeAt(0)), 0, 255]), 17)
    expect(bytes.length).toBe(17)
    const dump = hexDump(bytes).split('\n')
    expect(dump[0]).toBe('00000000  50 4b 03 04 68 65 6c 6c  6f 20 77 6f 72 6c 64 21  |PK..hello world!|')
    expect(dump[1]).toBe(`00000010  21${' '.repeat(21)}  ${' '.repeat(23)}  |!|`)
    expect(base64Size(b64([1, 2, 3, 4]))).toBe(4)
    expect(base64Size('')).toBe(0)
  })
})

describe('binary bodies in cURL', () => {
  it('imports --data-binary @file and -T as the binary mode', () => {
    const { spec } = parseCurl(`curl https://h/up -H 'Content-Type: image/png' --data-binary @./img/logo.png`)
    expect(spec.method).toBe('POST')
    expect(spec.body).toEqual({ mode: 'binary', fileName: 'logo.png', contentType: 'image/png' })
    expect(spec.headers).toEqual([])
    expect(parseCurl('curl -T report.pdf https://h/files').spec).toMatchObject({ method: 'PUT', body: { mode: 'binary', fileName: 'report.pdf' } })
    expect(parseCurl(`curl https://h --data-raw '@x'`).spec.body).toEqual({ mode: 'text', content: '@x' })
  })

  it('exports the binary mode as --data-binary', () => {
    const spec = { ...defaultRequestSpec(), method: 'PUT', url: 'https://h', body: { mode: 'binary' as const, fileName: 'a b.zip', fileBase64: 'AA==' } }
    const out = toCurl(spec)
    expect(out).toContain(`'Content-Type: application/octet-stream'`)
    expect(out).toContain(`--data-binary '@a b.zip'`)
  })
})
