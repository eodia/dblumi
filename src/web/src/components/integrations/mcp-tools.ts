/**
 * The tools of dblumi's MCP server (`src/server/crates/mcp/src/tools.rs`), described for the
 * in-app documentation. `tools/list` needs a token, so this list mirrors the server's and must
 * change with it.
 */
import type { JsonSchema } from './openapi'

export type Localized = { readonly fr: string; readonly en: string }

export interface McpParam {
  readonly name: string
  readonly type: string
  readonly required: boolean
  readonly description: Localized
}

export interface McpTool {
  readonly name: string
  readonly title: Localized
  readonly description: Localized
  readonly params: readonly McpParam[]
  /** Arguments of a sample `tools/call`. */
  readonly example: Readonly<Record<string, unknown>>
}

export const MCP_DEFAULT_LIMIT = 100
export const MCP_MAX_LIMIT = 1000

const connectionId: McpParam = {
  name: 'connectionId',
  type: 'string',
  required: true,
  description: { fr: 'Identifiant de la connexion (donné par list_connections).', en: 'Connection id (from list_connections).' },
}
const database: McpParam = {
  name: 'database',
  type: 'string',
  required: false,
  description: {
    fr: 'Base du serveur de la connexion ; par défaut, celle de la connexion.',
    en: "Database of the connection's server; defaults to the connection's own.",
  },
}
const limit: McpParam = {
  name: 'limit',
  type: `integer (1–${MCP_MAX_LIMIT})`,
  required: false,
  description: { fr: `Nombre maximal de lignes renvoyées (défaut ${MCP_DEFAULT_LIMIT}).`, en: `Maximum rows returned (default ${MCP_DEFAULT_LIMIT}).` },
}

export const MCP_TOOLS: readonly McpTool[] = [
  {
    name: 'list_connections',
    title: { fr: 'Lister les connexions', en: 'List connections' },
    description: {
      fr: 'Liste les connexions de bases de données que l’utilisateur peut utiliser dans dblumi (id, nom, pilote, base, environnement, lecture seule).',
      en: 'List the database connections the user may use in dblumi (id, name, driver, database, environment, readOnly).',
    },
    params: [],
    example: {},
  },
  {
    name: 'list_databases',
    title: { fr: 'Lister les bases', en: 'List databases' },
    description: {
      fr: 'Liste les bases du serveur d’une connexion (vide pour SQLite).',
      en: "List the databases of a connection's server (empty for SQLite).",
    },
    params: [connectionId],
    example: { connectionId: '<connectionId>' },
  },
  {
    name: 'list_tables',
    title: { fr: 'Lister les tables', en: 'List tables' },
    description: {
      fr: 'Liste les tables et vues d’une base, avec leur schéma et leur commentaire.',
      en: "List the tables and views of a connection's database, with their schema and comment.",
    },
    params: [connectionId, database],
    example: { connectionId: '<connectionId>' },
  },
  {
    name: 'describe_table',
    title: { fr: 'Décrire une table', en: 'Describe a table' },
    description: {
      fr: 'Décrit une table ou une vue : colonnes (type, nullabilité, clé primaire), index et clés étrangères.',
      en: 'Describe a table or view: columns (type, nullable, primary key), indexes and foreign keys.',
    },
    params: [
      connectionId,
      database,
      { name: 'table', type: 'string', required: true, description: { fr: 'Nom de la table ou de la vue (éventuellement schéma.table).', en: 'Table or view name (optionally schema.table).' } },
      { name: 'schema', type: 'string', required: false, description: { fr: 'Schéma de la table, quand la base en a plusieurs.', en: 'Schema of the table, when the database has several.' } },
    ],
    example: { connectionId: '<connectionId>', table: 'customers' },
  },
  {
    name: 'run_query',
    title: { fr: 'Exécuter une requête en lecture', en: 'Run a read-only query' },
    description: {
      fr: 'Exécute une instruction SQL en lecture seule (SELECT, WITH, SHOW, EXPLAIN…) et renvoie les lignes en tableau markdown. Écritures, DDL et instructions non reconnues sont refusées : lancez-les depuis l’éditeur de dblumi.',
      en: 'Run one read-only SQL statement (SELECT, WITH, SHOW, EXPLAIN…) and return the rows as a markdown table. Writes, DDL and unrecognised statements are refused: run them from the dblumi editor.',
    },
    params: [
      connectionId,
      database,
      { name: 'sql', type: 'string', required: true, description: { fr: 'L’instruction à exécuter.', en: 'The statement to run.' } },
      limit,
    ],
    example: { connectionId: '<connectionId>', sql: 'SELECT count(*) FROM customers', limit: 100 },
  },
  {
    name: 'list_saved_queries',
    title: { fr: 'Lister les requêtes enregistrées', en: 'List saved queries' },
    description: {
      fr: 'Liste les requêtes enregistrées de l’utilisateur (les siennes et celles partagées), éventuellement celles d’une seule connexion.',
      en: "List the user's saved queries (own and shared), optionally only those of one connection.",
    },
    params: [{ ...connectionId, required: false, description: { fr: 'Seulement les requêtes de cette connexion.', en: 'Only the queries of this connection.' } }],
    example: {},
  },
  {
    name: 'run_saved_query',
    title: { fr: 'Exécuter une requête enregistrée', en: 'Run a saved query' },
    description: {
      fr: 'Exécute une requête enregistrée (instructions en lecture seule uniquement) sur sa connexion et renvoie les lignes.',
      en: 'Run a saved query (read-only statements only) on its connection and return the rows.',
    },
    params: [
      { name: 'id', type: 'string', required: true, description: { fr: 'Identifiant de la requête (donné par list_saved_queries).', en: 'Saved query id (from list_saved_queries).' } },
      limit,
    ],
    example: { id: '<savedQueryId>' },
  },
]

/** The tool's `inputSchema` as `tools/list` returns it (English descriptions, like the server). */
export function inputSchemaOf(tool: McpTool): JsonSchema {
  const properties: Record<string, JsonSchema> = {}
  for (const p of tool.params) {
    properties[p.name] =
      p.name === 'limit'
        ? { type: 'integer', minimum: 1, maximum: MCP_MAX_LIMIT, default: MCP_DEFAULT_LIMIT, description: p.description.en }
        : { type: 'string', description: p.description.en }
  }
  return { type: 'object', properties, required: tool.params.filter((p) => p.required).map((p) => p.name), additionalProperties: false }
}

export function mcpUrl(origin: string): string {
  return `${origin.replace(/\/+$/, '')}/mcp`
}
