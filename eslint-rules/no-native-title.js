/**
 * AGENTS.md: hints use the `tooltip` attachment, never a native `title`.
 *
 * Reports a `title` attribute on an HTML element, and on a component imported
 * from `$lib/components/ui/` or `bits-ui`: those pass unknown props on to
 * their DOM element. Hand-written components with a `title` prop (PageHeader,
 * KpiCard, …) are fine. `src/lib/components/ui/` itself is exempt in the
 * config, because the shadcn CLI manages it.
 */
const PASS_THROUGH = /^(\$lib\/components\/ui\/|bits-ui$)/;

/** The root identifier of `Command.Item` or `Button`. */
function rootName(name) {
  let node = name;
  while (node.type === 'SvelteMemberExpressionName') node = node.object;
  return node.type === 'Identifier' ? node.name : null;
}

/** @type {import('eslint').Rule.RuleModule} */
export default {
  meta: {
    type: 'problem',
    docs: { description: 'Disallow native `title` hints; use the tooltip attachment' },
    messages: {
      native:
        "Use {@attach tooltip('…')} (or { truncated: true } for cut-off text) instead of a native title."
    },
    schema: []
  },
  create(context) {
    const passThrough = new Set();
    const candidates = [];
    return {
      ImportDeclaration(node) {
        if (!PASS_THROUGH.test(node.source.value)) return;
        for (const specifier of node.specifiers) passThrough.add(specifier.local.name);
      },
      'SvelteAttribute, SvelteShorthandAttribute'(node) {
        if (node.key.name === 'title') candidates.push(node);
      },
      // Imports are collected first, wherever the script sits in the file.
      'Program:exit'() {
        for (const node of candidates) {
          const element = node.parent.parent;
          const native =
            element.kind === 'html' ||
            (element.kind === 'special' && element.name.name === 'svelte:element') ||
            (element.kind === 'component' && passThrough.has(rootName(element.name)));
          if (native) context.report({ node, messageId: 'native' });
        }
      }
    };
  }
};
