module.exports = grammar({
  name: "rgide_rules",
  extras: ($) => [/\s/],
  rules: {
    source_file: ($) => repeat($._token),
    _token: ($) =>
      choice($.comment, $.string, $.number, $.identifier, $.punctuation),
    comment: ($) =>
      token(
        choice(
          seq("#", /.*/),
          seq("//", /.*/),
          seq("/*", /[^*]*\*+([^/*][^*]*\*+)*/, "/"),
        ),
      ),
    string: ($) =>
      token(
        choice(
          seq('"', repeat(choice(/[^"\\\n]/, seq("\\", /./))), '"'),
          seq("'", repeat(choice(/[^'\\\n]/, seq("\\", /./))), "'"),
        ),
      ),
    number: ($) => /\d+(\.\d+)?/,
    identifier: ($) => /[A-Za-z_][A-Za-z0-9_-]*/,
    punctuation: ($) => /[^A-Za-z0-9_\s"'#]/,
  },
});
