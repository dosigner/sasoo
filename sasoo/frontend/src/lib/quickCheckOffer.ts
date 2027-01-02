import { getPaperSkim } from '@/lib/api';

/** Automatic analysis waits for the reader when the paper is outside the saved profile. */
export async function shouldAskBeforeAnalysis(paperId: string): Promise<boolean> {
  try {
    return (await getPaperSkim(paperId)).familiarity.familiarity === 'unfamiliar';
  } catch {
    // The local skim is advisory: without it, keep the user's auto-analysis setting.
    return false;
  }
}
