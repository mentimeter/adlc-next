type Run = {
  id: number;
  run_attempt: number;
  head_sha: string;
  head_branch: string;
  event: string;
  conclusion: string;
  head_repository: { full_name: string } | null;
};
type Job = { id: number; name: string; conclusion: string; html_url?: string };
type Comment = { body: string; user?: { login: string } };
type Issue = Comment & { number: number; labels: { name: string }[]; pull_request?: unknown };
type Input = {
  repository: string;
  runs: Run[];
  jobs: Job[];
  issue: Issue | null;
  comments: Comment[];
};
type Action =
  | { type: "createIssue"; title: string; body: string; labels: string[] }
  | { type: "updateIssue"; title: string; labels: string[] }
  | { type: "createComment"; body: string }
  | { type: "close" };
type Options = { repository: string; token: string; fetch?: typeof fetch };

export function decide(_input: Input): { actions: Action[] } {
  throw new Error("Implement the main watch decision.");
}

export async function runWatch(_options: Options): Promise<void> {
  throw new Error("Implement the main watch API calls.");
}
