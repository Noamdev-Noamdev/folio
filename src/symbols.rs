//! Clickable symbol palette (like Texmaker's side panel).

pub const GROUPS: &[(&str, &[(&str, &str)])] = &[
    (
        "Grieks",
        &[
            ("α", "\\alpha"), ("β", "\\beta"), ("γ", "\\gamma"), ("δ", "\\delta"), ("ε", "\\varepsilon"),
            ("ζ", "\\zeta"), ("η", "\\eta"), ("θ", "\\theta"), ("ι", "\\iota"), ("κ", "\\kappa"),
            ("λ", "\\lambda"), ("μ", "\\mu"), ("ν", "\\nu"), ("ξ", "\\xi"), ("π", "\\pi"), ("ρ", "\\rho"),
            ("σ", "\\sigma"), ("τ", "\\tau"), ("υ", "\\upsilon"), ("φ", "\\varphi"), ("χ", "\\chi"),
            ("ψ", "\\psi"), ("ω", "\\omega"), ("Γ", "\\Gamma"), ("Δ", "\\Delta"), ("Θ", "\\Theta"),
            ("Λ", "\\Lambda"), ("Ξ", "\\Xi"), ("Π", "\\Pi"), ("Σ", "\\Sigma"), ("Φ", "\\Phi"), ("Ψ", "\\Psi"),
            ("Ω", "\\Omega"),
        ],
    ),
    (
        "Relaties",
        &[
            ("≤", "\\leq"), ("≥", "\\geq"), ("≠", "\\neq"), ("≈", "\\approx"), ("≡", "\\equiv"), ("∼", "\\sim"),
            ("≃", "\\simeq"), ("∝", "\\propto"), ("≪", "\\ll"), ("≫", "\\gg"), ("∈", "\\in"), ("∉", "\\notin"),
            ("⊂", "\\subset"), ("⊆", "\\subseteq"), ("⊃", "\\supset"), ("⊇", "\\supseteq"), ("⊥", "\\perp"),
            ("∥", "\\parallel"),
        ],
    ),
    (
        "Operatoren",
        &[
            ("±", "\\pm"), ("∓", "\\mp"), ("×", "\\times"), ("÷", "\\div"), ("·", "\\cdot"), ("∘", "\\circ"),
            ("⊗", "\\otimes"), ("⊕", "\\oplus"), ("∪", "\\cup"), ("∩", "\\cap"), ("∧", "\\wedge"), ("∨", "\\vee"),
            ("¬", "\\neg"), ("∑", "\\sum"), ("∏", "\\prod"), ("∫", "\\int"), ("∮", "\\oint"), ("√", "\\sqrt{}"),
            ("∂", "\\partial"), ("∇", "\\nabla"), ("∞", "\\infty"), ("∅", "\\emptyset"), ("∀", "\\forall"),
            ("∃", "\\exists"), ("ℏ", "\\hbar"), ("ℓ", "\\ell"), ("°", "^\\circ"),
        ],
    ),
    (
        "Pijlen",
        &[
            ("→", "\\to"), ("←", "\\leftarrow"), ("↔", "\\leftrightarrow"), ("⇒", "\\Rightarrow"),
            ("⇐", "\\Leftarrow"), ("⇔", "\\Leftrightarrow"), ("↦", "\\mapsto"), ("↑", "\\uparrow"),
            ("↓", "\\downarrow"), ("⟶", "\\longrightarrow"), ("⟹", "\\implies"), ("⟺", "\\iff"),
        ],
    ),
    (
        "Verzamelingen",
        &[("ℕ", "\\mathbb{N}"), ("ℤ", "\\mathbb{Z}"), ("ℚ", "\\mathbb{Q}"), ("ℝ", "\\mathbb{R}"), ("ℂ", "\\mathbb{C}")],
    ),
];
