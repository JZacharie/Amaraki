//! Phase 4 — Engagement Lead: Business Rules Injection, Quality Gates &
//! Full BMAD -> Software Factory (2 loops) -> Pre-Prod Canary -> MEP SRE -> Run H24 lifecycle (#97).

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BmadStage {
    /// 1. Interview BMAD (assistée Humain + IA) -> spécifications fonctionnelles & issue BMAD
    InterviewBmad,
    /// 2. Software Factory — Planification (architecture, Terraform, ressources, budgets, ROI)
    FactoryPlanification,
    /// 3. Arbitrage Décideur (Go / No-Go sur Coût, Besoin, Délai, ROI)
    ArbitrageDecideur,
    /// 4. Software Factory — Dev & Intégration (code, tests fonctionnels, SIT complets)
    FactoryDevIntegration,
    /// 5. Vérif Pré-Prod & Canari Key Users (validation humaine assistée IA, retour UX vers BMAD)
    VerifPreProdCanari,
    /// 6. Bascule & MEP SRE (planification humaine SRE + connexion données sensibles prod)
    BasculeMepSre,
    /// 7. Run H24 Agentic SRE (Pré-Prod & Prod + boucle métriques FinOps/ressources)
    RunH24AgenticSre,
}

impl BmadStage {
    /// Returns true when the stage requires explicit human validation (alone or AI-assisted).
    pub fn requires_human_validation(self) -> bool {
        matches!(
            self,
            Self::InterviewBmad
                | Self::ArbitrageDecideur
                | Self::VerifPreProdCanari
                | Self::BasculeMepSre
        )
    }

    #[allow(dead_code)]
    pub fn next_on_approval(self) -> Option<Self> {
        match self {
            Self::InterviewBmad => Some(Self::FactoryPlanification),
            Self::FactoryPlanification => Some(Self::ArbitrageDecideur),
            Self::ArbitrageDecideur => Some(Self::FactoryDevIntegration),
            Self::FactoryDevIntegration => Some(Self::VerifPreProdCanari),
            Self::VerifPreProdCanari => Some(Self::BasculeMepSre),
            Self::BasculeMepSre => Some(Self::RunH24AgenticSre),
            Self::RunH24AgenticSre => None,
        }
    }
}

/// Output of Software Factory Loop 1 (Planification) sent back to the BMAD object for arbitrage.
#[allow(dead_code)]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlanningImpactReport {
    pub mission_id: String,
    pub terraform_changes: Vec<String>,
    pub estimated_monthly_infra_usd: f64,
    pub estimated_build_tokens_usd: f64,
    pub estimated_delivery_days: u32,
    pub estimated_roi_summary: String,
    pub security_constraints: Vec<String>,
}

/// Feedback from Key Users exploiting the Pre-Prod Canary interface.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PreProdCanaryFeedback {
    pub mission_id: String,
    pub reviewer: String,
    pub approved_for_prod: bool,
    pub ux_notes: String,
    pub requested_adjustments: Vec<String>,
}

impl PreProdCanaryFeedback {
    /// Determines whether feedback promotes to MEP SRE or loops back to BMAD issue refinement.
    pub fn next_stage(&self) -> BmadStage {
        if self.approved_for_prod && self.requested_adjustments.is_empty() {
            BmadStage::BasculeMepSre
        } else {
            BmadStage::InterviewBmad
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BusinessRuleConstraint {
    pub id: i64,
    pub name: String,
    pub rule_type: String,
    pub description: String,
}

/// Renders Mnemosyne business rules into an immutable contractual constraints block
/// injected into the Specialist's system prompt before Job launch.
pub fn render_contract_rules_block(
    mission_id: &str,
    sensitivity_level: &str,
    rules: &[BusinessRuleConstraint],
) -> String {
    let mut out = format!(
        "=== CONTRAT DE MISSION & RÈGLES OBLIGATOIRES (mission={}, sensibilité={}) ===\n",
        mission_id, sensitivity_level
    );
    if rules.is_empty() {
        out.push_str("- Respecter les standards de sécurité, tests et qualité de la plateforme.\n");
    } else {
        for r in rules {
            out.push_str(&format!(
                "- [Règle #{} · {}] {} : {}\n",
                r.id, r.rule_type, r.name, r.description
            ));
        }
    }
    out.push_str("=== FIN DES CONTRAINTES CONTRACTUELLES ===");
    out
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QualityGateInput {
    pub unit_tests_passed: bool,
    pub sit_tests_passed: bool,
    pub lint_clean: bool,
    pub critical_security_findings: u32,
    pub actual_cost_usd: f64,
    pub budget_cap_usd: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QualityGateVerdict {
    pub passed: bool,
    pub blocking_reasons: Vec<String>,
}

/// Deterministic Engagement Lead Quality Gate verification prior to Pre-Prod promotion.
pub fn evaluate_quality_gates(input: &QualityGateInput) -> QualityGateVerdict {
    let mut blocking = Vec::new();
    if !input.unit_tests_passed {
        blocking.push("Tests unitaires en échec".to_string());
    }
    if !input.sit_tests_passed {
        blocking.push("Tests d'intégration système (SIT) en échec".to_string());
    }
    if !input.lint_clean {
        blocking.push("Vérification lint / formatage non conforme".to_string());
    }
    if input.critical_security_findings > 0 {
        blocking.push(format!(
            "{} vulnérabilité(s) sécurité critique(s) détectée(s)",
            input.critical_security_findings
        ));
    }
    if let Some(cap) = input.budget_cap_usd {
        if input.actual_cost_usd > cap {
            blocking.push(format!(
                "Dépassement budgétaire FinOps ({:.2}$ > plafond {:.2}$)",
                input.actual_cost_usd, cap
            ));
        }
    }

    QualityGateVerdict {
        passed: blocking.is_empty(),
        blocking_reasons: blocking,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_bmad_human_gates_and_transitions() {
        assert!(BmadStage::InterviewBmad.requires_human_validation());
        assert!(!BmadStage::FactoryPlanification.requires_human_validation());
        assert!(BmadStage::ArbitrageDecideur.requires_human_validation());
        assert!(!BmadStage::FactoryDevIntegration.requires_human_validation());
        assert!(BmadStage::VerifPreProdCanari.requires_human_validation());
        assert!(BmadStage::BasculeMepSre.requires_human_validation());
        assert!(!BmadStage::RunH24AgenticSre.requires_human_validation());

        assert_eq!(
            BmadStage::InterviewBmad.next_on_approval(),
            Some(BmadStage::FactoryPlanification)
        );
        assert_eq!(
            BmadStage::ArbitrageDecideur.next_on_approval(),
            Some(BmadStage::FactoryDevIntegration)
        );
    }

    #[test]
    fn test_preprod_canary_feedback_routes_back_to_bmad_when_adjustments_needed() {
        let needs_fix = PreProdCanaryFeedback {
            mission_id: "m-10".to_string(),
            reviewer: "key-user-1".to_string(),
            approved_for_prod: false,
            ux_notes: "Formulaire trop dense".to_string(),
            requested_adjustments: vec!["Simplifier l'écran d'arbitrage".to_string()],
        };
        assert_eq!(needs_fix.next_stage(), BmadStage::InterviewBmad);

        let approved = PreProdCanaryFeedback {
            approved_for_prod: true,
            requested_adjustments: vec![],
            ..needs_fix
        };
        assert_eq!(approved.next_stage(), BmadStage::BasculeMepSre);
    }

    #[test]
    fn test_evaluate_quality_gates_blocks_on_failures_and_budget() {
        let ok = evaluate_quality_gates(&QualityGateInput {
            unit_tests_passed: true,
            sit_tests_passed: true,
            lint_clean: true,
            critical_security_findings: 0,
            actual_cost_usd: 1.25,
            budget_cap_usd: Some(5.0),
        });
        assert!(ok.passed);

        let bad = evaluate_quality_gates(&QualityGateInput {
            unit_tests_passed: true,
            sit_tests_passed: false,
            lint_clean: true,
            critical_security_findings: 1,
            actual_cost_usd: 6.50,
            budget_cap_usd: Some(5.0),
        });
        assert!(!bad.passed);
        assert_eq!(bad.blocking_reasons.len(), 3);
    }
}
