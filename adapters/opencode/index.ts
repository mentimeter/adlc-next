import { plugin } from "./undo.mjs";

// The OpenCode plugin of adlc-next. It registers the hooks; undo.mjs holds what each one does.
export default {
  id: "adlc-next",
  async setup(ctx) {
    const adlc = plugin(ctx, import.meta.url);
    await ctx.tool.hook("execute.before", adlc.before);
    await ctx.tool.hook("execute.after", adlc.after);
    await ctx.tool.transform(e => e.add(adlc.tool()));
    await ctx.command.transform(e => e.add(adlc.command()));
    adlc.observe();
    return adlc.close;
  },
};
