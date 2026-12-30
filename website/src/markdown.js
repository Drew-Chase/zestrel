// Turns release notes into elements. Only text gets through, never HTML from the notes.
import {marked} from "marked";

const PLAIN = {strong: "strong", em: "em", del: "del"};

function element(name, tokens, add = inline) {
  const made = document.createElement(name);
  made.append(...add(tokens ?? []));
  return made;
}

function link(token) {
  const words = inline(token.tokens);
  const url = URL.parse(token.href, location.href);
  // Visitors only go to GitHub when they choose to, through the link that says so.
  if (!url || !/^https?:$/.test(url.protocol) || /(^|\.)github\.com$/.test(url.hostname)) return words;
  const made = document.createElement("a");
  made.className = "link";
  made.href = url.href;
  made.append(...words);
  return [made];
}

function inline(tokens) {
  return tokens.flatMap(token => {
    if (token.type in PLAIN) return [element(PLAIN[token.type], token.tokens)];
    if (token.type === "link") return link(token);
    if (token.type === "br") return [document.createElement("br")];
    if (token.type === "html") return [];
    if (token.type === "codespan") {
      const code = document.createElement("code");
      code.textContent = token.text;
      return [code];
    }
    return token.tokens ? inline(token.tokens) : [token.text ?? ""];
  });
}

function blocks(tokens) {
  return tokens.flatMap(token => {
    switch (token.type) {
      case "heading": return [element(token.depth > 3 ? "h4" : "h3", token.tokens)];
      case "paragraph": return [element("p", token.tokens)];
      case "blockquote": return [element("blockquote", token.tokens, blocks)];
      case "list": return [element(token.ordered ? "ol" : "ul", token.items, items =>
        items.map(item => element("li", item.tokens, blocks)))];
      case "code": {
        const code = document.createElement("pre");
        code.textContent = token.text;
        return [code];
      }
      case "text": return token.tokens ? inline(token.tokens) : [token.text];
      case "table": return [element("p", [{type: "text", text: token.raw}])];
      default: return [];
    }
  });
}

export const elements = notes => blocks(marked.lexer(notes));
