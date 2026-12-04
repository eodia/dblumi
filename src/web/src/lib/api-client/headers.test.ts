import { describe, expect, it } from 'vitest'
import { HEADER_NAMES, headerValues, matchSuggestions } from './headers'

describe('header suggestions', () => {
  it('lists prefix matches before inner matches, case-insensitively', () => {
    const r = matchSuggestions(HEADER_NAMES, 'cont')
    expect(r.slice(0, 2)).toEqual(['Content-Disposition', 'Content-Encoding'])
    expect(r).toContain('Content-Type')
    expect(matchSuggestions(['X-Request-ID', 'Request-Foo'], 'request')).toEqual(['Request-Foo', 'X-Request-ID'])
  })

  it('suggests nothing once the text is an exact option', () => {
    expect(matchSuggestions(['application/json', 'application/json-patch+json'], 'Application/JSON')).toEqual(['application/json-patch+json'])
    expect(matchSuggestions(['gzip'], 'gzip')).toEqual([])
  })

  it('knows the usual values of a header by its name', () => {
    expect(headerValues(' content-TYPE ')).toContain('application/json')
    expect(headerValues('X-Unknown')).toEqual([])
  })
})
