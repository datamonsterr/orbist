(() => {
  "use strict";
  window.DCLogic = class {
    constructor(props) { this.props = props; this.state = {}; }
    setState() {}
  };

  const lookup = (scope, path) =>
    path.split(".").reduce((value, part) => (value == null ? value : value[part]), scope);
  const whole = /^\s*\{\{\s*([\w.$]+)\s*\}\}\s*$/;
  const fill = (text, scope) =>
    text.replace(/\{\{\s*([\w.$]+)\s*\}\}/g, (_, path) => lookup(scope, path) ?? "");
  const evaluate = (element, name, scope) => {
    const match = whole.exec(element.getAttribute(name) || "");
    return match ? lookup(scope, match[1]) : undefined;
  };

  function expand(node, scope) {
    if (node.nodeType === Node.TEXT_NODE) {
      node.textContent = fill(node.textContent, scope);
      return;
    }
    if (node.nodeType !== Node.ELEMENT_NODE) return;
    const tag = node.localName;
    if (tag === "sc-if") {
      const children = evaluate(node, "value", scope) ? [...node.childNodes] : [];
      node.replaceWith(...children);
      children.forEach(child => expand(child, scope));
      return;
    }
    if (tag === "sc-for") {
      const name = node.getAttribute("as");
      const output = [];
      for (const item of evaluate(node, "list", scope) || []) {
        for (const child of node.childNodes) {
          const copy = child.cloneNode(true);
          output.push([copy, { ...scope, [name]: item }]);
        }
      }
      node.replaceWith(...output.map(([copy]) => copy));
      output.forEach(([copy, inner]) => expand(copy, inner));
      return;
    }
    for (const attribute of [...node.attributes]) {
      if (attribute.name.startsWith("on")) node.removeAttribute(attribute.name);
      else if (attribute.value.includes("{{")) node.setAttribute(attribute.name, fill(attribute.value, scope));
    }
    [...node.childNodes].forEach(child => expand(child, scope));
  }

  document.addEventListener("DOMContentLoaded", () => {
    const script = document.querySelector("script[data-dc-script]");
    const overrides = window.orbistOverrides || { props: {}, state: {} };
    const declared = JSON.parse(script?.getAttribute("data-props") || "{}");
    const props = {};
    for (const [name, value] of Object.entries(declared)) {
      if (!name.startsWith("$") && "default" in value) props[name] = value.default;
    }
    Object.assign(props, overrides.props);
    let scope = {};
    if (script) {
      const Component = new Function("DCLogic", `${script.textContent}\nreturn Component;`)(window.DCLogic);
      const component = new Component(props);
      Object.assign(component.state, overrides.state);
      scope = component.renderVals ? component.renderVals() : {};
    }
    const root = document.querySelector("x-dc");
    if (root) expand(root, scope);
  });
})();
