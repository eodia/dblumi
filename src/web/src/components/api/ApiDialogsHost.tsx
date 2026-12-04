import { ConnectionModal } from '@/components/connections/ConnectionModal'
import { closeApiDialog, useApiDialogStore } from './api.store'
import { CollectionDocsDialog } from './CollectionDocsDialog'
import { DatasetsDialog } from './DatasetsDialog'
import { EnvironmentsDialog } from './EnvironmentsDialog'
import { GenerateDialog } from './GenerateDialog'
import { HistoryDialog } from './HistoryDialog'
import { ImportDialog } from './ImportDialog'
import { OpenApiSyncDialog } from './OpenApiSyncDialog'
import { ConfirmDialog, NameDialog } from './PromptDialogs'
import { RunnerDialog } from './RunnerDialog'
import { ScopeSettingsDialog } from './ScopeSettingsDialog'

/** Renders the API client dialog currently requested through `openApiDialog`. */
export function ApiDialogsHost() {
  const d = useApiDialogStore((s) => s.dialog)
  if (!d) return null
  switch (d.kind) {
    case 'environments': return <EnvironmentsDialog key={d.collectionId} collectionId={d.collectionId} />
    case 'scope': return <ScopeSettingsDialog key={`${d.collectionId}:${d.folderId}`} collectionId={d.collectionId} folderId={d.folderId} />
    case 'runner': return <RunnerDialog key={`${d.collectionId}:${d.folderId}`} collectionId={d.collectionId} folderId={d.folderId} />
    case 'datasets': return <DatasetsDialog key={d.collectionId} collectionId={d.collectionId} onClose={closeApiDialog} />
    case 'import': return <ImportDialog collectionId={d.collectionId} />
    case 'history': return <HistoryDialog collectionId={d.collectionId} />
    case 'openapiSync': return <OpenApiSyncDialog key={d.collectionId} collectionId={d.collectionId} />
    case 'docs': return <CollectionDocsDialog key={d.collectionId} collectionId={d.collectionId} />
    case 'generate': return <GenerateDialog collectionId={d.collectionId} tabId={d.tabId} />
    case 'collection': return <ConnectionModal key={d.editing?.id ?? 'new'} open editing={d.editing ?? undefined} initialSection="http" onClose={closeApiDialog} />
    case 'name': return <NameDialog title={d.title} value={d.value} onSubmit={d.onSubmit} />
    case 'confirm': return <ConfirmDialog title={d.title} message={d.message} onConfirm={d.onConfirm} />
  }
}
