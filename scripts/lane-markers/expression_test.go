package main

import (
	"encoding/json"
	"fmt"
	"math"
	"regexp"
	"strconv"
	"strings"
	"testing"
)

// A small evaluator for GitHub Actions expressions, enough to run ci.yml's own `if:` lines and
// `changes` outputs in a test (`full-run_test.go`) instead of a copy of them. It follows GitHub's
// documented semantics (docs.github.com, "Evaluate expressions"): `&&` and `||` return an operand,
// a missing property is null, `==` ignores string case and coerces mixed types to numbers.
// Anything it doesn't know is an error, never a guess.

var expressionToken = regexp.MustCompile(`^\s*('(?:[^']|'')*'|&&|\|\||==|!=|[!()\[\],.]|[A-Za-z_][A-Za-z0-9_-]*|\d+)`)

type expressionParser struct {
	tokens []string
	vars   map[string]any
	funcs  map[string]func(args []any) (any, error)
}

// evalExpression evaluates src, with or without its `${{ }}`.
func evalExpression(src string, vars map[string]any, funcs map[string]func([]any) (any, error)) (any, error) {
	src = strings.TrimSpace(src)
	if strings.HasPrefix(src, "${{") && strings.HasSuffix(src, "}}") {
		src = src[3 : len(src)-2]
	}
	p := &expressionParser{vars: vars, funcs: funcs}
	for rest := src; strings.TrimSpace(rest) != ""; {
		m := expressionToken.FindStringSubmatchIndex(rest)
		if m == nil {
			return nil, fmt.Errorf("can't read %q", rest)
		}
		p.tokens = append(p.tokens, rest[m[2]:m[3]])
		rest = rest[m[1]:]
	}
	v, err := p.or()
	if err == nil && len(p.tokens) > 0 {
		err = fmt.Errorf("left over: %v", p.tokens)
	}
	return v, err
}

func (p *expressionParser) take(want string) bool {
	if len(p.tokens) > 0 && p.tokens[0] == want {
		p.tokens = p.tokens[1:]
		return true
	}
	return false
}

func (p *expressionParser) or() (any, error)  { return p.logic("||", p.and, true) }
func (p *expressionParser) and() (any, error) { return p.logic("&&", p.equality, false) }

// logic folds `a op b op c`: the first operand whose truth is stopAt wins, else the last one.
func (p *expressionParser) logic(op string, next func() (any, error), stopAt bool) (any, error) {
	left, err := next()
	for err == nil && p.take(op) {
		var right any
		right, err = next()
		if truthy(left) != stopAt {
			left = right
		}
	}
	return left, err
}

func (p *expressionParser) equality() (any, error) {
	left, err := p.unary()
	for err == nil {
		negate := p.take("!=")
		if !negate && !p.take("==") {
			break
		}
		var right any
		right, err = p.unary()
		left = looseEqual(left, right) != negate
	}
	return left, err
}

func (p *expressionParser) unary() (any, error) {
	if p.take("!") {
		v, err := p.unary()
		return !truthy(v), err
	}
	v, err := p.primary()
	for err == nil {
		switch {
		case p.take("."):
			v, err = p.property(v, p.next())
		case p.take("["):
			var key any
			if key, err = p.or(); err == nil && !p.take("]") {
				err = fmt.Errorf("want `]`, got %v", p.tokens)
			}
			if err == nil {
				v, err = p.property(v, fmt.Sprint(key))
			}
		default:
			return v, nil
		}
	}
	return v, err
}

func (p *expressionParser) next() string {
	if len(p.tokens) == 0 {
		return ""
	}
	t := p.tokens[0]
	p.tokens = p.tokens[1:]
	return t
}

func (p *expressionParser) property(v any, name string) (any, error) {
	switch v := v.(type) {
	case nil:
		return nil, nil
	case map[string]any:
		return v[name], nil
	}
	return nil, fmt.Errorf("%v has no property %q", v, name)
}

func (p *expressionParser) primary() (any, error) {
	t := p.next()
	switch {
	case t == "(":
		v, err := p.or()
		if err == nil && !p.take(")") {
			err = fmt.Errorf("want `)`, got %v", p.tokens)
		}
		return v, err
	case strings.HasPrefix(t, "'"):
		return strings.ReplaceAll(t[1:len(t)-1], "''", "'"), nil
	case t == "true" || t == "false":
		return t == "true", nil
	case t == "null":
		return nil, nil
	}
	if n, err := strconv.ParseFloat(t, 64); err == nil {
		return n, nil
	}
	if p.take("(") {
		return p.call(t)
	}
	v, known := p.vars[t]
	if !known {
		return nil, fmt.Errorf("unknown name %q", t)
	}
	return v, nil
}

func (p *expressionParser) call(name string) (any, error) {
	var args []any
	for !p.take(")") {
		if len(args) > 0 && !p.take(",") {
			return nil, fmt.Errorf("%s: want `,`, got %v", name, p.tokens)
		}
		v, err := p.or()
		if err != nil {
			return nil, err
		}
		args = append(args, v)
	}
	if name == "fromJSON" {
		var v any
		err := json.Unmarshal(fmt.Append(nil, args...), &v)
		return v, err
	}
	f, known := p.funcs[name]
	if !known {
		return nil, fmt.Errorf("unknown function %s", name)
	}
	return f(args)
}

func truthy(v any) bool {
	switch v := v.(type) {
	case nil:
		return false
	case bool:
		return v
	case string:
		return v != ""
	case float64:
		return v != 0 && !math.IsNaN(v)
	}
	return true
}

func looseEqual(a, b any) bool {
	if s, ok := a.(string); ok {
		if u, ok := b.(string); ok {
			return strings.EqualFold(s, u)
		}
	}
	return number(a) == number(b)
}

func number(v any) float64 {
	switch v := v.(type) {
	case nil:
		return 0
	case bool:
		if v {
			return 1
		}
		return 0
	case float64:
		return v
	case string:
		if strings.TrimSpace(v) == "" {
			return 0
		}
		if n, err := strconv.ParseFloat(strings.TrimSpace(v), 64); err == nil {
			return n
		}
	}
	return math.NaN()
}

func TestEvalExpression(t *testing.T) {
	vars := map[string]any{"a": map[string]any{"on": "true", "off": "false", "b-c": "x"}, "raw": `{"lane":{"verified":true}}`}
	for src, want := range map[string]any{
		"a.on == 'true' && 'yes' || 'no'":      "yes",
		"a.off == 'true' && 'yes' || 'no'":     "no",
		"a.missing || 'run'":                   "run",
		"a.missing == true":                    false, // null is 0, true is 1
		"a.on == true":                         false, // a word is no number
		"!fromJSON(raw)['lane'].verified":      false,
		"a.b-c != 'x' || (a.on && !a.missing)": true,
		"${{ a.missing.deeper == null }}":      true,
		"false || false && true":               false,
		"true || false && false":               true,
		"a.on == 'TRUE'":                       true,
	} {
		got, err := evalExpression(src, vars, nil)
		if err != nil || got != want {
			t.Errorf("%s = %v, %v; want %v", src, got, err, want)
		}
	}
	for _, src := range []string{"b.on", "hashFiles('x')", "a.on == ", "a.on b", "a > b"} {
		if v, err := evalExpression(src, vars, nil); err == nil {
			t.Errorf("%s = %v, want an error", src, v)
		}
	}
}
