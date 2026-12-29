import { AppWorkspace, type WorkspacePreviewData } from "./AppWorkspace";

/**
 * Legacy import path. The former CRUD manager is now the full-viewport
 * AppWorkspace application shell, so any existing import keeps compiling
 * and renders the new unified desk.
 */

export type TournamentManagerPreviewData = WorkspacePreviewData;

export interface TournamentManagerProps {
  previewData?: TournamentManagerPreviewData;
  initialTournamentId?: string | null;
  initialUnlockPrompt?: boolean;
}

export function TournamentManager({
  previewData,
  initialTournamentId = null,
  initialUnlockPrompt = false,
}: TournamentManagerProps) {
  return (
    <AppWorkspace
      previewData={previewData}
      initialTournamentId={initialTournamentId}
      initialUnlockPrompt={initialUnlockPrompt}
    />
  );
}

export default TournamentManager;
